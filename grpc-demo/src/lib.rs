//! `grpc-demo` 库入口：提供基于 `tonic` 的 gRPC 服务端与客户端示例，
//! 涵盖 Unary（一元调用）、Server Streaming（服务端流）、Client Streaming（客户端流）
//! 以及 Bidirectional Streaming（双向流）四种通信模式。

#[allow(clippy::result_large_err)]
pub mod pb {
    //! 由 `proto/device.proto` 自动生成的 Protobuf 消息与 gRPC 服务定义。
    tonic::include_proto!("device.v1");
}

pub mod service;
