//! `grpc-demo` 集成测试：通过 `tokio::io::duplex` 内存全双工流承载真实 `tonic` HTTP/2 gRPC 协议栈，
//! 验证四种 gRPC 通信模式的正常行为与参数校验、错误状态码等边界条件（不依赖宿主网络端口权限）。

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
use tonic::Code;
use tonic::transport::server::Connected;
use tonic::transport::{Channel, Endpoint, Server, Uri};
use tower::service_fn;

use grpc_demo::pb::device_service_client::DeviceServiceClient;
use grpc_demo::pb::{
    ControlCommand, DeviceStatus, GetDeviceRequest, ReadingPoint, SubscribeMetricsRequest,
};
use grpc_demo::service::{DemoDeviceService, MAX_STREAM_SAMPLES};

/// 包装 `DuplexStream` 并实现 `Connected` trait，供 `tonic` 服务端接收内存连接。
struct DuplexServerIo(DuplexStream);

impl Connected for DuplexServerIo {
    type ConnectInfo = ();

    fn connect_info(&self) -> Self::ConnectInfo {}
}

impl AsyncRead for DuplexServerIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for DuplexServerIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// 测试辅助结构：持有一个在内存全双工通道上运行的 gRPC 服务端及优雅关闭通道。
struct TestServer {
    client: DeviceServiceClient<Channel>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
}

impl TestServer {
    /// 启动测试用 gRPC 服务端并通过内存 connector 建立客户端连接。
    async fn start() -> Self {
        let (conn_tx, conn_rx) = mpsc::channel::<io::Result<DuplexServerIo>>(4);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let service = DemoDeviceService::new_with_demo_devices().into_server();

        let join_handle = tokio::spawn(async move {
            Server::builder()
                .add_service(service)
                .serve_with_incoming_shutdown(ReceiverStream::new(conn_rx), async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        let channel = Endpoint::try_from("http://[::]:50051")
            .expect("Valid dummy endpoint URI")
            .connect_with_connector(service_fn(move |_: Uri| {
                let conn_tx = conn_tx.clone();
                async move {
                    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
                    conn_tx
                        .send(Ok(DuplexServerIo(server_io)))
                        .await
                        .map_err(|_| {
                            io::Error::new(
                                io::ErrorKind::ConnectionRefused,
                                "test gRPC server shut down",
                            )
                        })?;
                    Ok::<_, io::Error>(TokioIo::new(client_io))
                }
            }))
            .await
            .expect("Failed to connect in-memory gRPC test client");

        Self {
            client: DeviceServiceClient::new(channel),
            shutdown_tx: Some(shutdown_tx),
            join_handle,
        }
    }

    /// 优雅关闭测试服务端并回收后台任务。
    async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.join_handle
            .await
            .expect("Server task panicked")
            .expect("Server exited with transport error");
    }
}

#[tokio::test]
async fn unary_get_device_success_and_error_cases() {
    let mut srv = TestServer::start().await;

    // 1. 正常查询已知设备
    let snapshot = srv
        .client
        .get_device(GetDeviceRequest {
            device_id: "sensor-alpha".to_string(),
        })
        .await
        .expect("Expected get_device to succeed")
        .into_inner();

    assert_eq!(snapshot.device_id, "sensor-alpha");
    assert_eq!(snapshot.model_name, "TempProbe-X1");
    assert_eq!(snapshot.status, DeviceStatus::Online as i32);
    assert_eq!(snapshot.temperature_celsius, 24);

    // 2. 查询不存在的设备应返回 NOT_FOUND
    let not_found_err = srv
        .client
        .get_device(GetDeviceRequest {
            device_id: "unknown-device".to_string(),
        })
        .await
        .expect_err("Expected NOT_FOUND for unknown device");
    assert_eq!(not_found_err.code(), Code::NotFound);

    // 3. 空 device_id 或带首尾空格的 device_id 应返回 INVALID_ARGUMENT
    let empty_err = srv
        .client
        .get_device(GetDeviceRequest {
            device_id: String::new(),
        })
        .await
        .expect_err("Expected INVALID_ARGUMENT for empty device_id");
    assert_eq!(empty_err.code(), Code::InvalidArgument);

    let whitespace_err = srv
        .client
        .get_device(GetDeviceRequest {
            device_id: " sensor-alpha ".to_string(),
        })
        .await
        .expect_err("Expected INVALID_ARGUMENT for device_id with whitespace");
    assert_eq!(whitespace_err.code(), Code::InvalidArgument);

    srv.shutdown().await;
}

#[tokio::test]
async fn server_streaming_subscribe_metrics_flow_and_bounds() {
    let mut srv = TestServer::start().await;

    // 1. 订阅 4 条采样点（interval_ms = 0 立即返回）
    let mut stream = srv
        .client
        .subscribe_metrics(SubscribeMetricsRequest {
            device_id: "sensor-beta".to_string(),
            sample_count: 4,
            interval_ms: 0,
        })
        .await
        .expect("Expected subscribe_metrics to start")
        .into_inner();

    let mut points = Vec::new();
    while let Some(item) = stream.next().await {
        points.push(item.expect("Expected valid metric point from stream"));
    }

    assert_eq!(points.len(), 4);
    assert_eq!(points[0].sequence, 1);
    assert_eq!(points[0].temperature_celsius, 68);
    assert_eq!(points[3].sequence, 4);

    // 2. sample_count = 0 应被拒绝
    let zero_err = srv
        .client
        .subscribe_metrics(SubscribeMetricsRequest {
            device_id: "sensor-beta".to_string(),
            sample_count: 0,
            interval_ms: 0,
        })
        .await
        .expect_err("Expected INVALID_ARGUMENT for sample_count = 0");
    assert_eq!(zero_err.code(), Code::InvalidArgument);

    // 3. sample_count 超过 MAX_STREAM_SAMPLES 应被拒绝
    let overflow_err = srv
        .client
        .subscribe_metrics(SubscribeMetricsRequest {
            device_id: "sensor-beta".to_string(),
            sample_count: MAX_STREAM_SAMPLES + 1,
            interval_ms: 0,
        })
        .await
        .expect_err("Expected INVALID_ARGUMENT for excessive sample_count");
    assert_eq!(overflow_err.code(), Code::InvalidArgument);

    srv.shutdown().await;
}

#[tokio::test]
async fn client_streaming_upload_readings_aggregation_and_validation() {
    let mut srv = TestServer::start().await;

    // 1. 上传 4 条有效读数，验证 min/max/avg 聚合结果
    let points = vec![
        ReadingPoint {
            device_id: "sensor-alpha".to_string(),
            sequence: 1,
            temperature_celsius: 20,
        },
        ReadingPoint {
            device_id: "sensor-alpha".to_string(),
            sequence: 2,
            temperature_celsius: 24,
        },
        ReadingPoint {
            device_id: "sensor-alpha".to_string(),
            sequence: 3,
            temperature_celsius: 28,
        },
        ReadingPoint {
            device_id: "sensor-alpha".to_string(),
            sequence: 4,
            temperature_celsius: 32,
        },
    ];

    let summary = srv
        .client
        .upload_readings(tokio_stream::iter(points))
        .await
        .expect("Expected upload_readings to succeed")
        .into_inner();

    assert_eq!(summary.device_id, "sensor-alpha");
    assert_eq!(summary.accepted_count, 4);
    assert_eq!(summary.min_celsius, 20);
    assert_eq!(summary.max_celsius, 32);
    assert_eq!(summary.average_celsius, 26);

    // 2. 空流上传应返回 INVALID_ARGUMENT
    let empty_stream_err = srv
        .client
        .upload_readings(tokio_stream::empty::<ReadingPoint>())
        .await
        .expect_err("Expected INVALID_ARGUMENT for empty upload stream");
    assert_eq!(empty_stream_err.code(), Code::InvalidArgument);

    // 3. 流中包含不同 device_id 应返回 INVALID_ARGUMENT
    let mixed_points = vec![
        ReadingPoint {
            device_id: "sensor-alpha".to_string(),
            sequence: 1,
            temperature_celsius: 22,
        },
        ReadingPoint {
            device_id: "sensor-beta".to_string(),
            sequence: 2,
            temperature_celsius: 25,
        },
    ];
    let mixed_err = srv
        .client
        .upload_readings(tokio_stream::iter(mixed_points))
        .await
        .expect_err("Expected INVALID_ARGUMENT for mixed device_id in one stream");
    assert_eq!(mixed_err.code(), Code::InvalidArgument);

    // 4. 温度越界应返回 INVALID_ARGUMENT
    let out_of_range_points = vec![ReadingPoint {
        device_id: "sensor-alpha".to_string(),
        sequence: 1,
        temperature_celsius: 999,
    }];
    let range_err = srv
        .client
        .upload_readings(tokio_stream::iter(out_of_range_points))
        .await
        .expect_err("Expected INVALID_ARGUMENT for out-of-range temperature");
    assert_eq!(range_err.code(), Code::InvalidArgument);

    srv.shutdown().await;
}

#[tokio::test]
async fn bidirectional_streaming_command_channel_behavior() {
    let mut srv = TestServer::start().await;

    let commands = vec![
        ControlCommand {
            command_id: "c-1".to_string(),
            device_id: "sensor-alpha".to_string(),
            action: "ping".to_string(),
        },
        // gateway-01 处于 Maintenance 模式，reboot 应返回 accepted = false，但流继续
        ControlCommand {
            command_id: "c-2".to_string(),
            device_id: "gateway-01".to_string(),
            action: "reboot".to_string(),
        },
        // 紧接着对 gateway-01 执行 ping 应返回 accepted = true
        ControlCommand {
            command_id: "c-3".to_string(),
            device_id: "gateway-01".to_string(),
            action: "ping".to_string(),
        },
        // 未知动作应返回 accepted = false
        ControlCommand {
            command_id: "c-4".to_string(),
            device_id: "sensor-alpha".to_string(),
            action: "self-destruct".to_string(),
        },
    ];

    let mut ack_stream = srv
        .client
        .command_channel(tokio_stream::iter(commands))
        .await
        .expect("Expected command_channel to open")
        .into_inner();

    let mut acks = Vec::new();
    while let Some(item) = ack_stream.next().await {
        acks.push(item.expect("Expected valid CommandAck from stream"));
    }

    assert_eq!(acks.len(), 4);
    assert!(acks[0].accepted);
    assert!(!acks[1].accepted);
    assert!(acks[1].detail_message.contains("maintenance"));
    assert!(acks[2].accepted);
    assert!(!acks[3].accepted);
    assert!(acks[3].detail_message.contains("Unsupported action"));

    srv.shutdown().await;
}
