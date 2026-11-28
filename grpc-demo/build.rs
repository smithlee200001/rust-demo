//! 编译期构建脚本：使用内置的 `protoc` 二进制编译 `proto/device.proto`，
//! 自动生成 `tonic` 服务端与客户端的 Rust 代码。

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    // 监听 proto 文件变化，更新时触发重新编译
    println!("cargo:rerun-if-changed=proto/device.proto");

    // 获取 vendored 的 protoc 可执行文件路径，避免依赖宿主环境预装 protoc
    let protoc_path = protoc_bin_vendored::protoc_bin_path()?;

    // SAFETY: build.rs 在单线程构建脚本进程中运行，设置 PROTOC 环境变量供 prost-build 读取是安全的。
    unsafe {
        std::env::set_var("PROTOC", protoc_path);
    }

    tonic_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_protos(&["proto/device.proto"], &["proto"])?;

    Ok(())
}
