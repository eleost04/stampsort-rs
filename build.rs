use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=winres/icon.ico");
    println!("cargo:rerun-if-changed=winres/app.rc");
    if env::var("TARGET").unwrap() == "x86_64-pc-windows-gnu" {
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("app.o");
        let tool = env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
        let status = Command::new(tool)
            .args(["-i", "winres/app.rc", "-O", "coff", "-o"])
            .arg(&output)
            .status()
            .expect("需要 MinGW windres");
        assert!(status.success());
        println!("cargo:rustc-link-arg={}", output.display());
    }
}
