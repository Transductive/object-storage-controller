fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = "proto/r2_controller.proto";
    println!("cargo:rerun-if-changed={file}");
    let mut protobuf = prost_build::Config::new();
    protobuf.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
    tonic_prost_build::configure()
        .type_attribute(".", "#[derive(serde::Serialize, serde::Deserialize)]")
        .compile_with_config(protobuf, &[file], &["proto"])?;
    Ok(())
}
