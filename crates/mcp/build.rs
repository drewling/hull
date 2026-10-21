use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_python3)");
    match Command::new("python3").arg("--version").status() {
        Ok(status) if status.success() => println!("cargo:rustc-cfg=has_python3"),
        _ => println!("cargo:warning=python3 not found; hull-mcp protocol tests will be ignored"),
    }
}
