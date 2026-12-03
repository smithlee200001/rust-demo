//! 演示多路信号监听，以及从正常运行、清理到退出的两阶段关闭流程。

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::{io, process::ExitCode, time::Duration};
use tokio::time::sleep;

/// 表示本次通知在清理期间的权限。首次收到任意一种都会开始清理。
#[derive(Clone, Copy)]
enum ShutdownSignal {
    GracefulOnly,
    Forceable,
}

/// 把平台监听器的接收结果映射为关闭请求，同时记录触发来源。
/// 流若意外结束则返回错误，防止循环把已关闭的流当成连续到达的信号。
fn received(event: Option<()>, name: &str, policy: ShutdownSignal) -> io::Result<ShutdownSignal> {
    event.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("{name} listener closed"),
        )
    })?;
    println!("Received {name}");
    Ok(policy)
}

/// 从同一组监听器重复接收通知。模拟工作最多运行一分钟，作为独立于系统信号的本地关闭来源。
/// 正常清理完毕返回成功，清理期间收到可强制退出的通知返回失败，监听错误交给调用方。
async fn run(
    mut next_signal: impl AsyncFnMut() -> io::Result<ShutdownSignal>,
) -> io::Result<ExitCode> {
    println!("Ready (PID {})", std::process::id());
    tokio::select! {
        signal = next_signal() => { signal?; }
        _ = sleep(Duration::from_secs(60)) => println!("Local work finished"),
    }

    println!("Starting cleanup");
    // 用固定计时器模拟收尾；在循环外创建，重复的温和请求不会重新计算期限。
    let cleanup = sleep(Duration::from_secs(3));
    tokio::pin!(cleanup);
    loop {
        tokio::select! {
            _ = &mut cleanup => {
                println!("Cleanup completed");
                return Ok(ExitCode::SUCCESS);
            }
            signal = next_signal() => match signal? {
                ShutdownSignal::GracefulOnly => println!("Cleanup already in progress"),
                ShutdownSignal::Forceable => {
                    println!("Cleanup interrupted");
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
    }
}

/// 在 Tokio 运行时内安装系统监听器，使注册失败能沿正常错误路径返回。
#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<ExitCode> {
    #[cfg(unix)]
    return unix::listen().await;
    #[cfg(windows)]
    return windows::listen().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Instant;

    /// 按给定顺序模拟离散通知。耗尽后继续等待，令 Tokio 的虚拟时钟推进到下一期限。
    async fn simulate(events: &[ShutdownSignal]) -> (ExitCode, Duration) {
        let mut iter = events.iter().copied();
        let start = Instant::now();
        let code = run(async || match iter.next() {
            Some(signal) => Ok(signal),
            None => std::future::pending().await,
        })
        .await
        .expect("simulation failed");
        (code, start.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_hangup_allows_cleanup_to_finish() {
        let result = simulate(&[ShutdownSignal::GracefulOnly; 2]).await;
        assert_eq!(result, (ExitCode::SUCCESS, Duration::from_secs(3)));
    }

    #[tokio::test(start_paused = true)]
    async fn forceable_request_during_cleanup_exits_early() {
        let result = simulate(&[ShutdownSignal::GracefulOnly, ShutdownSignal::Forceable]).await;
        assert_eq!(result, (ExitCode::FAILURE, Duration::ZERO));
    }

    #[tokio::test(start_paused = true)]
    async fn first_forceable_request_still_allows_cleanup() {
        let result = simulate(&[ShutdownSignal::Forceable]).await;
        assert_eq!(result, (ExitCode::SUCCESS, Duration::from_secs(3)));
    }

    #[tokio::test(start_paused = true)]
    async fn local_work_can_finish_without_signals() {
        let result = simulate(&[]).await;
        assert_eq!(result, (ExitCode::SUCCESS, Duration::from_secs(63)));
    }
}
