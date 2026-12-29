// Example build.rs invoking `asn1-cli` to generate Rust UPER/APER and COER modules into OUT_DIR.
use std::path::PathBuf;
use std::process::Command;
use std::{env, fs};

fn run_codegen(bin: &str, subcmd: &str, spec: &str, include_dir: &str, root: &str, out_path: &PathBuf) {
    let output = Command::new(bin)
        .args([subcmd, spec, "-I", include_dir, "--root", root])
        .output()
        .expect("failed to invoke asn1-cli");
    if !output.status.success() {
        panic!(
            "asn1-cli {} failed: {}",
            subcmd,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::write(out_path, output.stdout).expect("failed to write generated Rust codec");
}

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let bin = env::var("ASN1X_BIN").unwrap_or_else(|_| "asn1-cli".to_owned());
    let spec = "../../tests/fixtures/bundle11_etsi_3gpp_smoke.asn";
    let include_dir = "../../tests/fixtures";
    let root = "ETSI-ITS-Smoke";

    println!("cargo:rerun-if-changed={spec}");
    run_codegen(&bin, "gen", spec, include_dir, root, &out_dir.join("etsi_per.rs"));
    run_codegen(&bin, "gen-oer", spec, include_dir, root, &out_dir.join("etsi_oer.rs"));
}
