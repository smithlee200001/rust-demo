//! 只需要等待一次键盘中断时，Unix 与 Windows 可以共用同一入口。

/// 首次轮询时注册监听；收到一次通知即返回，注册错误由 main 报告。
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    println!("Press Ctrl+C to exit");
    tokio::signal::ctrl_c().await?;
    println!("Received Ctrl+C");
    Ok(())
}
