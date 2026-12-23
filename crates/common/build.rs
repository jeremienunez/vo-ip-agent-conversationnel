//! Compiles the gRPC contracts.
//!
//! `protox` is a protobuf compiler written in Rust, so building the workspace
//! does not need a system `protoc`.

const PROTOS: &[&str] = &["proto/common.proto", "proto/sip.proto"];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    println!("cargo:rerun-if-changed=migrations");

    tonic_build::configure()
        // These payloads are large compared to the rest of the event.
        .boxed(".voip.sip.SipEvent.payload.registration")
        .boxed(".voip.sip.SipEvent.payload.call")
        .compile_fds(protox::compile(PROTOS, ["proto"])?)?;
    Ok(())
}
