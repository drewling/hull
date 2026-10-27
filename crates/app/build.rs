fn main() {
    println!("cargo:rerun-if-changed=src/launch_signpost.c");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/launch_signpost.c")
            .warnings(true)
            .compile("hull_launch_signpost");
    }
}
