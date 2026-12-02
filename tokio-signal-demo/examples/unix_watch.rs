//! 在 Unix 上单独观察一种信号，展示原始编号与同一监听器的重复接收。

/// 无参数时观察 SIGUSR1，也可传入本机的信号编号；无效或禁止注册的编号会返回错误。
#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    use std::{env, io};
    use tokio::signal::unix::{SignalKind, signal};

    let mut args = env::args_os().skip(1);
    let kind = match args.next() {
        None => SignalKind::user_defined1(),
        Some(arg) => {
            let number = arg
                .to_str()
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "expected a signal number")
                })?;
            SignalKind::from_raw(number)
        }
    };
    if args.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected at most one signal number",
        ));
    }
    let mut listener = signal(kind)?;
    println!(
        "Watching signal {} (PID {})",
        kind.as_raw_value(),
        std::process::id()
    );
    // 同种信号可能合并；这里等待两次可观察到的通知，并逐次打印确认。
    for count in 1..=2 {
        listener.recv().await.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "signal listener closed")
        })?;
        println!("Received notification {count}");
    }
    Ok(())
}

/// 非 Unix 环境仍可构建整个案例包，并给出该示例的平台要求。
#[cfg(not(unix))]
fn main() {
    eprintln!("This example requires Unix");
}
