fn main() {
    println!("cargo:rerun-if-changed=src/composer_pill/control_glass.m");
    println!("cargo:rerun-if-changed=src/quick_entry/service.m");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon();
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/composer_pill/control_glass.m")
            .file("src/quick_entry/service.m")
            .flag("-fobjc-arc")
            .compile("hull_appkit");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Carbon");
    }
}

#[cfg(windows)]
fn embed_windows_icon() {
    use std::{fs, path::PathBuf};

    const ARTWORK: &str = "../../assets/icon/about.png";
    println!("cargo:rerun-if-changed={ARTWORK}");
    let png = fs::read(ARTWORK).expect("read the checked-in Hull artwork");
    assert_eq!(
        png.get(16..26),
        Some([0, 0, 1, 0, 0, 0, 1, 0, 8, 6].as_slice()),
        "Hull artwork must be a 256px RGBA PNG"
    );

    // Windows uses zero in the ICO dimension fields for 256px. Preserve the PNG payload.
    let mut icon = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    icon.extend(
        u32::try_from(png.len())
            .expect("Hull artwork fits in an ICO")
            .to_le_bytes(),
    );
    icon.extend(22u32.to_le_bytes());
    icon.extend(png);
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"));
    fs::write(out.join("hull.ico"), icon).expect("write the Windows icon");

    // GPUI loads icon group ID 1 from the host executable when registering its window class.
    let resource = out.join("hull.rc");
    fs::write(&resource, "1 ICON \"hull.ico\"\n").expect("write the Windows icon resource");
    embed_resource::compile(resource, embed_resource::ParamsIncludeDirs([out]))
        .manifest_optional()
        .expect("compile the Hull Windows icon resource");
}
