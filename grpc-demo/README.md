# gRPC 四种通信模式演示（`tonic` + `prost`）

独立的 Rust Edition 2024 Cargo 工程，演示如何使用 `tonic` 与 `prost` 定义并实现 gRPC 服务端与客户端，完整覆盖 **Unary（一元调用）**、**Server Streaming（服务端流）**、**Client Streaming（客户端流）** 与 **Bidirectional Streaming（双向流）** 四种通信模式。

## 特性与设计

- **无需手动预装 `protoc`**：构建脚本 `build.rs` 通过 `protoc-bin-vendored` 提供内置的 `protoc` 编译器，配合 `tonic-build` 在编译期将 `proto/device.proto` 自动编译为强类型 Rust 服务端 Trait 与客户端 Stub。
- **四种通信模式全覆盖**：
  1. **Unary RPC (`GetDevice`)**：按 `device_id` 查询单个设备的型号、工作状态枚举（`DeviceStatus`）与当前温度快照。
  2. **Server Streaming RPC (`SubscribeMetrics`)**：客户端指定采样条数 `sample_count` 与采样间隔 `interval_ms`，服务端通过异步通道持续推送 `MetricPoint` 数据流。
  3. **Client Streaming RPC (`UploadReadings`)**：客户端流式上传多条温度读数 `ReadingPoint`，服务端校验归属设备与温度边界后汇总返回条数、最小值、最大值和平均值 `ReadingSummary`。
  4. **Bidirectional Streaming RPC (`CommandChannel`)**：客户端与服务端建立全双工流，客户端连续发送控制指令 `ControlCommand`（`ping`、`calibrate`、`reboot`），服务端实时校验设备状态并逐条流式返回执行回执 `CommandAck`。
- **预置确定性内存设备目录**：
  - `sensor-alpha`（型号 `TempProbe-X1`，状态 `DEVICE_STATUS_ONLINE`，基准温度 `24°C`）
  - `sensor-beta`（型号 `TempProbe-X2`，状态 `DEVICE_STATUS_DEGRADED`，基准温度 `68°C`）
  - `gateway-01`（型号 `EdgeHub-Pro`，状态 `DEVICE_STATUS_MAINTENANCE`，基准温度 `35°C`；在维护状态下拒绝 `calibrate` / `reboot`，但允许 `ping`）

## 目录结构

```text
grpc-demo/
├── Cargo.toml                 # 工程配置与依赖声明
├── build.rs                   # 编译期 Protobuf 代码生成脚本
├── proto/
│   └── device.proto           # Protobuf v3 接口与消息定义
├── src/
│   ├── lib.rs                 # 库入口，导出生成的 pb 模块与服务端实现
│   ├── service.rs             # DeviceService 服务端实现与参数边界校验
│   └── main.rs                # 支持自包含演示、独立服务端与独立客户端三种 CLI 模式
└── tests/
    └── grpc_integration.rs    # 四种 RPC 模式与错误边界的端到端集成测试
```

## 运行方式

进入 `grpc-demo` 目录执行：

```bash
cd grpc-demo
```

### 1. 默认自包含演示模式（推荐）

不传参数（或传入 `demo`）时，程序会在进程内通过 `tokio::io::duplex` 内存全双工通道启动嵌入式 HTTP/2 gRPC 服务端，随后自动运行客户端依次完成四种模式的调用演示，并在完成后优雅关闭服务端：

```bash
cargo run
```

### 2. 独立服务端与客户端模式

也可以在两个终端中分别启动服务端与客户端：

```bash
# 终端 1：启动服务端（默认监听 127.0.0.1:50051）
cd grpc-demo
cargo run -- server 127.0.0.1:50051

# 终端 2：启动客户端连接指定端点
cd grpc-demo
cargo run -- client http://127.0.0.1:50051
```

## 边界约束与错误处理

服务端对外部输入执行显式边界校验，并通过标准 gRPC 状态码返回英文错误信息：

- `device_id`：非空、不允许首尾空白字符，且长度不超过 64 字节，否则返回 `INVALID_ARGUMENT`；未注册设备返回 `NOT_FOUND`。
- `SubscribeMetrics`：`sample_count` 必须在 `1..=100` 之间，`interval_ms` 不超过 `5000` 毫秒，超出范围返回 `INVALID_ARGUMENT`。
- `UploadReadings`：流不能为空（至少 1 条读数），单次最多上传 `1000` 条（超出返回 `RESOURCE_EXHAUSTED`）；同一流中的 `device_id` 必须一致，温度值必须在 `-100..=300` 摄氏度范围内。
- `CommandChannel`：`command_id` 与 `action` 必须为 `1..=64` 个非空白字节；未知设备或维护模式下的写操作在回执中设置 `accepted = false` 并说明原因，不主动断开双向流。

## 验证命令

在 `grpc-demo` 目录执行：

```bash
cargo fmt
cargo fmt --check
cargo check
cargo clippy --all-targets -- -D warnings
cargo test
```

## 限制说明

- 本案例的数据存储在进程内只读内存映射中，演示的是确定性的模拟遥测与控制逻辑，不连接真实硬件传感器或外部数据库。
- 传输层采用明文 HTTP/2（h2c），未启用 TLS 证书认证或拦截器鉴权。
