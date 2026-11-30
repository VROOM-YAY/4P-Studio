//! Compresses the built app executable into `OUT_DIR/payload.bin` so the installer can embed it.
//!
//! `update.bat` sets `FOURP_PAYLOAD` to the freshly built (icon-stamped) app exe. Without it,
//! the default release output is used; if neither exists an empty payload is embedded and the
//! installer reports that at runtime instead of failing the build.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-env-changed=FOURP_PAYLOAD");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let payload_path = env::var_os("FOURP_PAYLOAD").map(PathBuf::from).unwrap_or_else(|| {
        manifest_dir.join("../../target/x86_64-pc-windows-gnu/release/fourp-studio.exe")
    });
    println!("cargo:rerun-if-changed={}", payload_path.display());

    let compressed = match fs::read(&payload_path) {
        Ok(bytes) => miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 9),
        Err(err) => {
            println!(
                "cargo:warning=installer payload not found at {} ({err}); run update.bat",
                payload_path.display()
            );
            Vec::new()
        }
    };

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("payload.bin");
    fs::write(out, compressed).expect("write payload.bin");
}
