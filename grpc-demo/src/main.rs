//! `grpc-demo` 可执行程序入口。
//!
//! 支持三种运行模式：
//! - 默认模式（无参数或 `demo`）：使用内存全双工通道（`tokio::io::duplex`）启动嵌入式 gRPC 服务端，
//!   随后使用 `DeviceServiceClient` 依次演示 Unary、Server Streaming、Client Streaming
//!   与 Bidirectional Streaming 四种 RPC 调用，完成后优雅关闭服务端并退出。
//! - `server [ADDR]`：作为独立 gRPC 服务端持续监听指定 TCP 地址（默认 `127.0.0.1:50051`）。
//! - `client [ENDPOINT]`：连接已启动的 gRPC TCP 服务端（默认 `http://127.0.0.1:50051`）并执行四种调用演示。

use std::error::Error;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::server::Connected;
use tonic::transport::{Channel, Endpoint, Server, Uri};
use tower::service_fn;

use grpc_demo::pb::device_service_client::DeviceServiceClient;
use grpc_demo::pb::{
    ControlCommand, DeviceStatus, GetDeviceRequest, ReadingPoint, SubscribeMetricsRequest,
};
use grpc_demo::service::DemoDeviceService;

/// 默认独立监听地址。
const DEFAULT_LISTEN_ADDR: &str = "127.0.0.1:50051";

/// CLI 运行模式枚举。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RunMode {
    /// 自包含演示模式：进程内启动内存通道服务端并运行客户端全流程后退出。
    SelfContainedDemo,
    /// 仅启动服务端监听指定 TCP 地址。
    ServerOnly(SocketAddr),
    /// 仅作为客户端连接指定 gRPC TCP 端点。
    ClientOnly(String),
}

/// 包装 `DuplexStream` 并实现 `tonic::transport::server::Connected`，
/// 使其可作为 `tonic::transport::Server::serve_with_incoming_shutdown` 的传输流。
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

/// 解析命令行参数。
fn parse_args<I>(mut args: I) -> Result<RunMode, String>
where
    I: Iterator<Item = String>,
{
    let Some(subcmd) = args.next() else {
        return Ok(RunMode::SelfContainedDemo);
    };

    match subcmd.as_str() {
        "demo" => Ok(RunMode::SelfContainedDemo),
        "server" => {
            let raw_addr = args
                .next()
                .unwrap_or_else(|| DEFAULT_LISTEN_ADDR.to_string());
            let addr: SocketAddr = raw_addr
                .parse()
                .map_err(|e| format!("invalid server bind address '{raw_addr}': {e}"))?;
            Ok(RunMode::ServerOnly(addr))
        }
        "client" => {
            let endpoint = args
                .next()
                .unwrap_or_else(|| format!("http://{DEFAULT_LISTEN_ADDR}"));
            Ok(RunMode::ClientOnly(endpoint))
        }
        other => Err(format!(
            "unknown subcommand '{other}'. Usage: grpc-demo [demo | server [ADDR] | client [ENDPOINT]]"
        )),
    }
}

/// 使用已连接的 `DeviceServiceClient` 依次执行四种 gRPC 通信模式并输出英文日志。
async fn run_client_walkthrough(
    client: &mut DeviceServiceClient<Channel>,
) -> Result<(), Box<dyn Error>> {
    // 1. Unary RPC
    println!("\n--- 1. Unary RPC: GetDevice ---");
    let unary_resp = client
        .get_device(GetDeviceRequest {
            device_id: "sensor-alpha".to_string(),
        })
        .await?
        .into_inner();
    let status_enum =
        DeviceStatus::try_from(unary_resp.status).unwrap_or(DeviceStatus::Unspecified);
    println!(
        "[client] Unary response: device_id={}, model={}, status={:?}, temp={}C",
        unary_resp.device_id, unary_resp.model_name, status_enum, unary_resp.temperature_celsius
    );

    // 2. Server Streaming RPC
    println!("\n--- 2. Server Streaming RPC: SubscribeMetrics ---");
    let mut metric_stream = client
        .subscribe_metrics(SubscribeMetricsRequest {
            device_id: "sensor-alpha".to_string(),
            sample_count: 3,
            interval_ms: 20,
        })
        .await?
        .into_inner();

    while let Some(point) = metric_stream.next().await {
        let point = point?;
        println!(
            "[client] Stream metric #{}: device_id={}, cpu={}%, temp={}C",
            point.sequence, point.device_id, point.cpu_usage_percent, point.temperature_celsius
        );
    }

    // 3. Client Streaming RPC
    println!("\n--- 3. Client Streaming RPC: UploadReadings ---");
    let readings = vec![
        ReadingPoint {
            device_id: "sensor-beta".to_string(),
            sequence: 1,
            temperature_celsius: 65,
        },
        ReadingPoint {
            device_id: "sensor-beta".to_string(),
            sequence: 2,
            temperature_celsius: 70,
        },
        ReadingPoint {
            device_id: "sensor-beta".to_string(),
            sequence: 3,
            temperature_celsius: 69,
        },
    ];
    let summary = client
        .upload_readings(tokio_stream::iter(readings))
        .await?
        .into_inner();
    println!(
        "[client] Upload summary: device_id={}, count={}, min={}C, max={}C, avg={}C",
        summary.device_id,
        summary.accepted_count,
        summary.min_celsius,
        summary.max_celsius,
        summary.average_celsius
    );

    // 4. Bidirectional Streaming RPC
    println!("\n--- 4. Bidirectional Streaming RPC: CommandChannel ---");
    let commands = vec![
        ControlCommand {
            command_id: "cmd-101".to_string(),
            device_id: "sensor-alpha".to_string(),
            action: "ping".to_string(),
        },
        ControlCommand {
            command_id: "cmd-102".to_string(),
            device_id: "sensor-alpha".to_string(),
            action: "calibrate".to_string(),
        },
        ControlCommand {
            command_id: "cmd-103".to_string(),
            device_id: "gateway-01".to_string(),
            action: "reboot".to_string(),
        },
    ];

    let mut ack_stream = client
        .command_channel(tokio_stream::iter(commands))
        .await?
        .into_inner();

    while let Some(ack) = ack_stream.next().await {
        let ack = ack?;
        println!(
            "[client] Command ack: id={}, device_id={}, accepted={}, detail=\"{}\"",
            ack.command_id, ack.device_id, ack.accepted, ack.detail_message
        );
    }

    println!("\n[client] All 4 gRPC communication patterns completed successfully.");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mode = match parse_args(std::env::args().skip(1)) {
        Ok(m) => m,
        Err(msg) => {
            eprintln!("Error: {msg}");
            std::process::exit(2);
        }
    };

    match mode {
        RunMode::SelfContainedDemo => {
            println!(
                "[server] Starting embedded in-memory gRPC server (HTTP/2 over duplex stream)"
            );

            let (conn_tx, conn_rx) = mpsc::channel::<io::Result<DuplexServerIo>>(4);
            let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
            let service = DemoDeviceService::new_with_demo_devices().into_server();

            let server_handle = tokio::spawn(async move {
                Server::builder()
                    .add_service(service)
                    .serve_with_incoming_shutdown(ReceiverStream::new(conn_rx), async {
                        let _ = shutdown_rx.await;
                    })
                    .await
            });

            let channel = Endpoint::try_from("http://[::]:50051")?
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
                                    "in-memory gRPC server is shut down",
                                )
                            })?;
                        Ok::<_, io::Error>(TokioIo::new(client_io))
                    }
                }))
                .await?;

            let mut client = DeviceServiceClient::new(channel);
            let client_result = run_client_walkthrough(&mut client).await;

            // 触发服务端优雅退出并等待任务结束
            let _ = shutdown_tx.send(());
            server_handle.await??;
            println!("[server] Embedded gRPC server shut down cleanly.");

            client_result?;
        }
        RunMode::ServerOnly(addr) => {
            println!("[server] Listening for gRPC requests on {addr}");
            let service = DemoDeviceService::new_with_demo_devices().into_server();
            Server::builder().add_service(service).serve(addr).await?;
        }
        RunMode::ClientOnly(endpoint) => {
            println!("[client] Connecting to gRPC endpoint: {endpoint}");
            let mut client = DeviceServiceClient::connect(endpoint).await?;
            run_client_walkthrough(&mut client).await?;
        }
    }

    Ok(())
}
