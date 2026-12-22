//! Compiles the gRPC contracts.
//!
//! `protox` is a protobuf compiler written in Rust, so building the workspace
//! does not need a system `protoc`.

use std::path::PathBuf;
use std::{env, fs};

use prost::Message;

const PROTOS: &[&str] = &[
    "proto/common.proto",
    "proto/sip.proto",
    "proto/media.proto",
    "proto/routing.proto",
    "proto/provisioning.proto",
    "proto/auth.proto",
    "proto/monitoring.proto",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    println!("cargo:rerun-if-changed=migrations");

    let descriptors = protox::compile(PROTOS, ["proto"])?;

    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    fs::write(
        out_dir.join("voip_descriptor.bin"),
        descriptors.encode_to_vec(),
    )?;

    tonic_build::configure()
        .build_server(true)
        .build_client(true)
        // These payloads are large compared to the rest of the event.
        .boxed(".voip.sip.SipEvent.payload.registration")
        .boxed(".voip.sip.SipEvent.payload.call")
        .compile_fds(descriptors)?;

    Ok(())
}
