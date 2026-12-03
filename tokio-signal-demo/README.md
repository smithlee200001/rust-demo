# Tokio 系统信号

这个案例演示如何在异步程序中等待一次 Ctrl+C，以及如何持续监听多种系统信号，在清理期间响应第二次关闭请求。运行环境为 Unix 或 Windows，使用 Rust Edition 2024。请先在仓库根目录执行 `cd tokio-signal-demo`，下文的 Cargo 命令均在该目录执行。

## 只等一次 Ctrl+C

```sh
cargo run --example ctrl_c
```

按 Ctrl+C 后会打印 `Received Ctrl+C` 并正常退出。跨平台的 `tokio::signal::ctrl_c().await?` 在首次轮询时才注册，收到一次通知后返回。若要连续接收同一种事件，主示例展示了如何保留平台监听器并反复调用 `recv().await`。[最小示例](./examples/ctrl_c.rs) · [Tokio 信号模块](https://docs.rs/tokio/latest/tokio/signal/index.html)

## 在清理期间继续监听

```sh
cargo run
```

出现 `Ready (PID …)` 后，按一次 Ctrl+C 会看到 `Starting cleanup`。等待 3 秒，程序打印 `Cleanup completed` 并以状态码 0 退出。重新运行，在清理期间再按一次 Ctrl+C，会看到 `Cleanup interrupted`，程序以状态码 1 提前退出。

| 平台 | 事件 | 首次收到 | 清理期间再次收到该事件 |
| --- | --- | --- | --- |
| Unix | SIGINT（通常由 Ctrl+C 产生）、SIGTERM | 开始清理 | 提前退出 |
| Unix | SIGHUP | 开始清理 | 继续原有清理 |
| Windows | Ctrl+C、Ctrl+Break | 开始清理 | 提前退出 |
| Windows | 关闭控制台、注销、关机 | 尝试开始清理 | 继续原有清理，实际退出时机受系统控制 |

表中策略由应用定义。每次通知独立判断，例如 SIGHUP 开始清理后，SIGTERM 仍能使程序提前退出。这里用定时器模拟工作和清理。没有信号时，本地工作在 60 秒后结束，并走同一条清理路径。Windows 控制台监听注册失败时会记录原因，仅挂起信号分支，本地工作仍可结束。[关闭流程](./src/main.rs) · [Unix 实现](./src/unix.rs) · [Windows 实现](./src/windows.rs)

### 在 Unix 上发送信号

在第一个终端运行 `cargo run`。在第二个终端执行下面的 Bash 命令，把数字换成第一个终端打印的 PID。

```bash
pid=12345
kill -HUP "$pid"
# 看到 Starting cleanup 后，在 3 秒内执行下一行
kill -TERM "$pid"
```

要观察重复 SIGHUP 的效果，重新启动程序，更新 PID，把第二条信号也改为 `kill -HUP "$pid"`。程序会打印 `Cleanup already in progress`，并按原定时间正常退出。

### 在 Windows 上观察控制台事件

在 PowerShell 运行 `cargo run`，可用 Ctrl+C 验证两阶段关闭。支持 Break 键的控制台还可用 Ctrl+Break。关闭窗口时，系统可能在异步清理完成前终止进程。普通交互程序在注销或关机时也不能依赖收到对应通知；这些事件的投递与服务进程有关。[Tokio Windows API](https://docs.rs/tokio/latest/tokio/signal/windows/index.html) · [Windows 控制台事件及超时](https://learn.microsoft.com/en-us/windows/console/handlerroutine)

## 单独观察 Unix 信号

```bash
cargo run --example unix_watch
```

默认订阅 SIGUSR1。在第二个终端用观察器打印的 PID 执行 `kill -USR1 PID`，看到 `Received notification 1` 后再发一次，观察器收到第二次通知后退出。要改为 SIGUSR2，可在 Bash 中执行以下命令，再用 `kill -USR2 PID` 触发。信号编号由当前系统查询，观察器通过 `SignalKind::from_raw` 订阅并用 `as_raw_value` 显示编号。[观察器源码](./examples/unix_watch.rs)

```bash
cargo run --example unix_watch -- "$(kill -l USR2)"
```

选定固定信号时，可直接传入相应的 `SignalKind` 构造函数，省去数字转换。

| 用途 | 构造函数 |
| --- | --- |
| 终端中断、终止、挂断、退出 | `interrupt()`、`terminate()`、`hangup()`、`quit()` |
| 应用自定义通知 | `user_defined1()`、`user_defined2()` |
| 子进程状态、窗口大小变化 | `child()`、`window_change()` |
| 闹钟、管道、异步 I/O 通知 | `alarm()`、`pipe()`、`io()` |
| 状态查询（macOS 等部分系统支持） | `info()` |

## 接收语义与限制

- 同一种信号短时间内多次到达时，通知可能合并，因此每次 `recv()` 表示至少发生一次。多个已注册的同类监听器都能收到通知。需要精确计数或传递数据时，应使用通道或 IPC。
- `recv()` 支持取消。主示例把监听器放在 `tokio::select!` 外，某个分支获选后，其他分支可在下一轮继续使用原监听器。清理定时器同样只创建一次。
- Unix 首次注册某种信号，会改变该进程对它的默认处理方式。丢弃监听器后，Tokio 安装的处理器仍然有效。SIGKILL 和 SIGSTOP 无法捕获；无效或禁止注册的编号会产生错误。[Tokio Unix 信号说明](https://docs.rs/tokio/latest/tokio/signal/unix/struct.Signal.html)
