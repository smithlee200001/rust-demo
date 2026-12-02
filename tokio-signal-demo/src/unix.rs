//! Unix 端在输出就绪提示前注册全部监听器，清理期间继续接收后续信号。

use super::{ShutdownSignal::*, received, run};
use std::{io, process::ExitCode};
use tokio::signal::unix::{SignalKind, signal};

/// 注册或接收失败时返回 I/O 错误。每次只取消未选中的接收操作，监听器始终保留。
pub(super) async fn listen() -> io::Result<ExitCode> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    run(async || {
        tokio::select! {
            event = interrupt.recv() => received(event, "SIGINT", Forceable),
            event = terminate.recv() => received(event, "SIGTERM", Forceable),
            event = hangup.recv() => received(event, "SIGHUP", GracefulOnly),
        }
    })
    .await
}
