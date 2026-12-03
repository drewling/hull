fn main() {
    println!("cargo:rerun-if-changed=src/composer_pill/control_glass.m");
    println!("cargo:rerun-if-changed=src/glass_panes.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/composer_pill/control_glass.m")
            .file("src/glass_panes.m")
            .flag("-fobjc-arc")
            .compile("hull_control_glass");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
    }
}
