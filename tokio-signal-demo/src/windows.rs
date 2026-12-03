//! Windows 端通过控制台事件监听器区分键盘中断、关闭窗口、注销与关机。

use super::{ShutdownSignal::*, received, run};
use std::{future::pending, io, process::ExitCode};
use tokio::signal::windows::{self, CtrlBreak, CtrlC, CtrlClose, CtrlLogoff, CtrlShutdown};

/// 五种监听器类型不同，各自持有到演示结束，确保多轮接收之间订阅仍然有效。
struct Console {
    interrupt: CtrlC,
    ctrl_break: CtrlBreak,
    close: CtrlClose,
    logoff: CtrlLogoff,
    shutdown: CtrlShutdown,
}

impl Console {
    /// 在运行时内一次性完成注册；任一注册失败时释放已创建的监听器。
    fn register() -> io::Result<Self> {
        Ok(Self {
            interrupt: windows::ctrl_c()?,
            ctrl_break: windows::ctrl_break()?,
            close: windows::ctrl_close()?,
            logoff: windows::ctrl_logoff()?,
            shutdown: windows::ctrl_shutdown()?,
        })
    }
}

/// 注册失败时保留本地工作的完成路径。永久挂起的仅是信号分支，避免空循环或误触发关闭。
pub(super) async fn listen() -> io::Result<ExitCode> {
    let mut console = match Console::register() {
        Ok(console) => console,
        Err(error) => {
            eprintln!("Console listeners unavailable: {error}");
            return run(async || pending().await).await;
        }
    };
    run(async || {
        tokio::select! {
            event = console.interrupt.recv() => received(event, "Ctrl+C", Forceable),
            event = console.ctrl_break.recv() => received(event, "Ctrl+Break", Forceable),
            event = console.close.recv() => received(event, "console close", GracefulOnly),
            event = console.logoff.recv() => received(event, "logoff", GracefulOnly),
            event = console.shutdown.recv() => received(event, "shutdown", GracefulOnly),
        }
    })
    .await
}
