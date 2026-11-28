//! 设备遥测与控制 gRPC 服务端实现。
//!
//! 演示 `tonic` 的四种通信模式，并包含参数校验、固定上限边界检查与确定性的内存数据，
//! 方便在本地运行和集成测试中稳定复现。

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::{Stream, StreamExt};
use tonic::{Request, Response, Status, Streaming};

use crate::pb::device_service_server::{DeviceService, DeviceServiceServer};
use crate::pb::{
    CommandAck, ControlCommand, DeviceSnapshot, DeviceStatus, GetDeviceRequest, MetricPoint,
    ReadingPoint, ReadingSummary, SubscribeMetricsRequest,
};

/// 设备 ID 允许的最大 UTF-8 字节长度，防止超长标识耗尽内存。
pub const MAX_DEVICE_ID_BYTES: usize = 64;
/// 单次服务端流订阅允许的最大采样条数。
pub const MAX_STREAM_SAMPLES: u32 = 100;
/// 服务端流采样间隔允许的最大毫秒数。
pub const MAX_INTERVAL_MS: u32 = 5_000;
/// 客户端流单次上传允许的最大读数条数。
pub const MAX_UPLOAD_POINTS: u32 = 1_000;
/// 温度合法范围下限（摄氏度，接近绝对零度保护边界）。
pub const MIN_TEMP_CELSIUS: i32 = -100;
/// 温度合法范围上限（摄氏度）。
pub const MAX_TEMP_CELSIUS: i32 = 300;
/// 控制指令 ID 与动作名称的最大 UTF-8 字节长度。
pub const MAX_COMMAND_FIELD_BYTES: usize = 64;

/// 内存中的预置设备档案。
#[derive(Debug, Clone)]
pub struct DeviceProfile {
    /// 设备型号名称。
    pub model_name: String,
    /// 设备当前工作状态（强类型枚举）。
    pub status: DeviceStatus,
    /// 基准温度（摄氏度）。
    pub base_temperature_celsius: i32,
    /// 基准 CPU 使用率（百分比，0..=100）。
    pub base_cpu_percent: i32,
}

/// `DeviceService` 的内存实现。
///
/// 内部持有只读设备目录（通过 `Arc<BTreeMap<...>>` 在多线程间安全共享），
/// 不依赖外部数据库或硬件接口。
#[derive(Debug, Clone)]
pub struct DemoDeviceService {
    devices: Arc<BTreeMap<String, DeviceProfile>>,
}

impl Default for DemoDeviceService {
    fn default() -> Self {
        Self::new_with_demo_devices()
    }
}

impl DemoDeviceService {
    /// 使用预置的三台演示设备创建服务实例：
    /// - `sensor-alpha`：在线状态
    /// - `sensor-beta`：降级状态
    /// - `gateway-01`：维护状态
    pub fn new_with_demo_devices() -> Self {
        let mut map = BTreeMap::new();
        map.insert(
            "sensor-alpha".to_string(),
            DeviceProfile {
                model_name: "TempProbe-X1".to_string(),
                status: DeviceStatus::Online,
                base_temperature_celsius: 24,
                base_cpu_percent: 30,
            },
        );
        map.insert(
            "sensor-beta".to_string(),
            DeviceProfile {
                model_name: "TempProbe-X2".to_string(),
                status: DeviceStatus::Degraded,
                base_temperature_celsius: 68,
                base_cpu_percent: 82,
            },
        );
        map.insert(
            "gateway-01".to_string(),
            DeviceProfile {
                model_name: "EdgeHub-Pro".to_string(),
                status: DeviceStatus::Maintenance,
                base_temperature_celsius: 35,
                base_cpu_percent: 15,
            },
        );

        Self {
            devices: Arc::new(map),
        }
    }

    /// 将当前服务包装为 `tonic` 生成的 `DeviceServiceServer`。
    pub fn into_server(self) -> DeviceServiceServer<Self> {
        DeviceServiceServer::new(self)
    }

    /// 校验设备 ID 非空、无首尾空白且长度不超过 `MAX_DEVICE_ID_BYTES`。
    #[allow(clippy::result_large_err)]
    fn validate_device_id(raw: &str) -> Result<&str, Status> {
        if raw.is_empty() {
            return Err(Status::invalid_argument("device_id must not be empty"));
        }
        if raw.trim() != raw {
            return Err(Status::invalid_argument(
                "device_id must not contain leading or trailing whitespace",
            ));
        }
        if raw.len() > MAX_DEVICE_ID_BYTES {
            return Err(Status::invalid_argument(format!(
                "device_id exceeds maximum length of {MAX_DEVICE_ID_BYTES} bytes"
            )));
        }
        Ok(raw)
    }

    /// 查找已注册的设备档案；设备不存在时返回 `NOT_FOUND`。
    #[allow(clippy::result_large_err)]
    fn lookup_device(&self, device_id: &str) -> Result<&DeviceProfile, Status> {
        let id = Self::validate_device_id(device_id)?;
        self.devices
            .get(id)
            .ok_or_else(|| Status::not_found(format!("device '{id}' was not found")))
    }
}

/// 服务端流与双向流的响应流类型别名。
type BoxStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

#[tonic::async_trait]
impl DeviceService for DemoDeviceService {
    type SubscribeMetricsStream = BoxStream<MetricPoint>;
    type CommandChannelStream = BoxStream<CommandAck>;

    /// 1. Unary RPC：查询指定设备的状态快照。
    async fn get_device(
        &self,
        request: Request<GetDeviceRequest>,
    ) -> Result<Response<DeviceSnapshot>, Status> {
        let req = request.into_inner();
        let profile = self.lookup_device(&req.device_id)?;

        let snapshot = DeviceSnapshot {
            device_id: req.device_id,
            model_name: profile.model_name.clone(),
            status: profile.status as i32,
            temperature_celsius: profile.base_temperature_celsius,
        };

        Ok(Response::new(snapshot))
    }

    /// 2. Server Streaming RPC：流式推送指定数量的设备指标采样点。
    ///
    /// 参数校验：
    /// - `device_id` 必须存在于目录中。
    /// - `sample_count` 必须在 `1..=MAX_STREAM_SAMPLES` 之间。
    /// - `interval_ms` 必须在 `0..=MAX_INTERVAL_MS` 之间（`0` 表示不休眠立即推送）。
    async fn subscribe_metrics(
        &self,
        request: Request<SubscribeMetricsRequest>,
    ) -> Result<Response<Self::SubscribeMetricsStream>, Status> {
        let req = request.into_inner();
        let profile = self.lookup_device(&req.device_id)?.clone();

        if req.sample_count == 0 || req.sample_count > MAX_STREAM_SAMPLES {
            return Err(Status::invalid_argument(format!(
                "sample_count must be between 1 and {MAX_STREAM_SAMPLES}"
            )));
        }
        if req.interval_ms > MAX_INTERVAL_MS {
            return Err(Status::invalid_argument(format!(
                "interval_ms must not exceed {MAX_INTERVAL_MS}"
            )));
        }

        let device_id = req.device_id;
        let sample_count = req.sample_count;
        let interval = Duration::from_millis(u64::from(req.interval_ms));

        let (tx, rx) = mpsc::channel(16);

        // 启动异步任务按序生成确定性的指标采样点；若客户端提前断开连接则安全退出。
        tokio::spawn(async move {
            for seq in 1..=sample_count {
                if !interval.is_zero() && seq > 1 {
                    tokio::time::sleep(interval).await;
                }

                // 生成围绕基准值小幅波动的确定性数据，便于测试断言。
                let offset = ((seq - 1) % 3) as i32;
                let point = MetricPoint {
                    device_id: device_id.clone(),
                    sequence: seq,
                    cpu_usage_percent: (profile.base_cpu_percent + offset * 2).clamp(0, 100),
                    temperature_celsius: profile.base_temperature_celsius + offset,
                };

                if tx.send(Ok(point)).await.is_err() {
                    // 客户端已关闭接收流，停止后续采样。
                    break;
                }
            }
        });

        let output_stream = ReceiverStream::new(rx);
        Ok(Response::new(Box::pin(output_stream)))
    }

    /// 3. Client Streaming RPC：接收客户端流式上传的多条温度读数并计算最小值、最大值与平均值。
    ///
    /// 边界约束：
    /// - 至少包含 1 条读数，且总数不超过 `MAX_UPLOAD_POINTS`。
    /// - 同一次流式上传中的所有读数必须属于同一个已注册的 `device_id`。
    /// - 每条读数的温度必须在 `MIN_TEMP_CELSIUS..=MAX_TEMP_CELSIUS` 范围内。
    async fn upload_readings(
        &self,
        request: Request<Streaming<ReadingPoint>>,
    ) -> Result<Response<ReadingSummary>, Status> {
        let mut stream = request.into_inner();

        let mut target_device_id: Option<String> = None;
        let mut count: u32 = 0;
        let mut min_temp = i32::MAX;
        let mut max_temp = i32::MIN;
        let mut sum_temp: i64 = 0;

        while let Some(item) = stream.next().await {
            let point = item?;

            if count >= MAX_UPLOAD_POINTS {
                return Err(Status::resource_exhausted(format!(
                    "upload stream exceeds maximum of {MAX_UPLOAD_POINTS} points"
                )));
            }

            // 校验温度数值范围
            if !(MIN_TEMP_CELSIUS..=MAX_TEMP_CELSIUS).contains(&point.temperature_celsius) {
                return Err(Status::invalid_argument(format!(
                    "temperature_celsius {} is outside valid range [{MIN_TEMP_CELSIUS}, {MAX_TEMP_CELSIUS}]",
                    point.temperature_celsius
                )));
            }

            // 首次收到读数时校验设备是否存在，后续读数必须保持同一 device_id
            match &target_device_id {
                None => {
                    self.lookup_device(&point.device_id)?;
                    target_device_id = Some(point.device_id);
                }
                Some(expected_id) => {
                    if &point.device_id != expected_id {
                        return Err(Status::invalid_argument(format!(
                            "inconsistent device_id in stream: expected '{expected_id}', got '{}'",
                            point.device_id
                        )));
                    }
                }
            }

            count += 1;
            min_temp = min_temp.min(point.temperature_celsius);
            max_temp = max_temp.max(point.temperature_celsius);
            sum_temp += i64::from(point.temperature_celsius);
        }

        let device_id = target_device_id.ok_or_else(|| {
            Status::invalid_argument("upload stream must contain at least one reading point")
        })?;

        let average_temp = (sum_temp / i64::from(count)) as i32;

        Ok(Response::new(ReadingSummary {
            device_id,
            accepted_count: count,
            min_celsius: min_temp,
            max_celsius: max_temp,
            average_celsius: average_temp,
        }))
    }

    /// 4. Bidirectional Streaming RPC：双向流实时处理设备控制指令。
    ///
    /// 每收到一条 `ControlCommand`，立即校验并生成一条 `CommandAck` 回执：
    /// - 支持的动作：`ping`、`calibrate`、`reboot`。
    /// - 若设备处于 `Maintenance`（维护模式），除 `ping` 以外的变更动作会被拒绝（`accepted = false`），
    ///   但不会中断整个双向流，方便客户端继续发送后续指令。
    async fn command_channel(
        &self,
        request: Request<Streaming<ControlCommand>>,
    ) -> Result<Response<Self::CommandChannelStream>, Status> {
        let mut inbound = request.into_inner();
        let devices = Arc::clone(&self.devices);
        let (tx, rx) = mpsc::channel(16);

        tokio::spawn(async move {
            while let Some(result) = inbound.next().await {
                let cmd = match result {
                    Ok(c) => c,
                    Err(err) => {
                        let _ = tx.send(Err(err)).await;
                        break;
                    }
                };

                // 校验 command_id 与 action 长度和格式
                if cmd.command_id.trim().is_empty()
                    || cmd.command_id.len() > MAX_COMMAND_FIELD_BYTES
                {
                    let _ = tx
                        .send(Err(Status::invalid_argument(
                            "command_id must be 1..=64 non-blank bytes",
                        )))
                        .await;
                    break;
                }
                if cmd.action.trim().is_empty() || cmd.action.len() > MAX_COMMAND_FIELD_BYTES {
                    let _ = tx
                        .send(Err(Status::invalid_argument(
                            "action must be 1..=64 non-blank bytes",
                        )))
                        .await;
                    break;
                }
                if let Err(status) = Self::validate_device_id(&cmd.device_id) {
                    let _ = tx.send(Err(status)).await;
                    break;
                }

                let ack = match devices.get(&cmd.device_id) {
                    None => CommandAck {
                        command_id: cmd.command_id,
                        device_id: cmd.device_id.clone(),
                        accepted: false,
                        detail_message: format!("Unknown device '{}'", cmd.device_id),
                    },
                    Some(profile) => {
                        let action_norm = cmd.action.trim().to_ascii_lowercase();
                        match (profile.status, action_norm.as_str()) {
                            (_, "ping") => CommandAck {
                                command_id: cmd.command_id,
                                device_id: cmd.device_id,
                                accepted: true,
                                detail_message: format!(
                                    "Pong from {} (status={:?})",
                                    profile.model_name, profile.status
                                ),
                            },
                            (DeviceStatus::Maintenance, "calibrate" | "reboot") => CommandAck {
                                command_id: cmd.command_id,
                                device_id: cmd.device_id,
                                accepted: false,
                                detail_message:
                                    "Action rejected because device is under maintenance"
                                        .to_string(),
                            },
                            (_, "calibrate") => CommandAck {
                                command_id: cmd.command_id,
                                device_id: cmd.device_id,
                                accepted: true,
                                detail_message: "Sensor calibration scheduled".to_string(),
                            },
                            (_, "reboot") => CommandAck {
                                command_id: cmd.command_id,
                                device_id: cmd.device_id,
                                accepted: true,
                                detail_message: "Warm reboot initiated".to_string(),
                            },
                            _ => CommandAck {
                                command_id: cmd.command_id,
                                device_id: cmd.device_id,
                                accepted: false,
                                detail_message: format!("Unsupported action '{}'", cmd.action),
                            },
                        }
                    }
                };

                if tx.send(Ok(ack)).await.is_err() {
                    break;
                }
            }
        });

        let output_stream = ReceiverStream::new(rx);
        Ok(Response::new(Box::pin(output_stream)))
    }
}
