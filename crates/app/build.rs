fn main() {
    println!("cargo:rerun-if-changed=src/composer_pill/control_glass.m");
    println!("cargo:rerun-if-changed=src/quick_entry/service.m");
    println!("cargo:rerun-if-changed=src/timing.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/composer_pill/control_glass.m")
            .file("src/quick_entry/service.m")
            .file("src/timing.m")
            .flag("-fobjc-arc")
            // An unchecked call to a newer macOS than we ship to crashes there.
            .flag("-Werror=unguarded-availability-new")
            .compile("hull_appkit");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Carbon");
    }
}
