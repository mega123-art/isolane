use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let protoc = protoc_bin_vendored::protoc_bin_path()?;
    let well_known = protoc_bin_vendored::include_path()?;

    // SAFETY: build scripts are single-threaded before any spawned work here.
    // The variable is process-local and only read by the code generator.
    unsafe {
        std::env::set_var("PROTOC", &protoc);
    }

    let proto = PathBuf::from("proto/isolane/v1/isolane.proto");
    let include = PathBuf::from("proto");

    tonic_prost_build::configure()
        .build_client(true)
        .build_server(true)
        .compile_protos(&[&proto], &[&include, &well_known])?;

    println!("cargo:rerun-if-changed={}", proto.display());
    println!("cargo:rerun-if-changed=build.rs");

    Ok(())
}
