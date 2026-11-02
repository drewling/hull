use std::env;
use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::{collections::HashSet, ffi::OsString};

#[path = "src/archive_path.rs"]
mod archive_path;
#[path = "src/cache_staging.rs"]
mod cache_staging;

use bzip2::read::BzDecoder;
use sha2::{Digest, Sha256};
use tar::Archive;

const RELEASE_BASE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";
const XCFRAMEWORK_RELEASE_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/xcframework";
const SHERPA_ONNX_STATIC_LIBS: &[&str] = &[
    "sherpa-onnx-c-api",
    "sherpa-onnx-core",
    "kaldi-decoder-core",
    "sherpa-onnx-kaldifst-core",
    "sherpa-onnx-fstfar",
    "sherpa-onnx-fst",
    "kaldi-native-fbank-core",
    "kissfft-float",
    "onnxruntime",
    "ssentencepiece_core",
    "utf8proc",
];

type DynError = Box<dyn Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinkMode {
    Static,
    Shared,
}

fn main() {
    if let Err(err) = try_main() {
        eprintln!("sherpa-onnx-sys build failed: {err}");
        std::process::exit(1);
    }
}

fn try_main() -> Result<(), DynError> {
    println!("cargo:rerun-if-env-changed=SHERPA_ONNX_LIB_DIR");
    println!("cargo:rerun-if-env-changed=SHERPA_ONNX_ARCHIVE_DIR");
    println!("cargo:rerun-if-env-changed=DOCS_RS");

    if env::var_os("DOCS_RS").is_some() {
        // docs.rs sets DOCS_RS=1; skip downloading/linking native libraries
        // so that `cargo doc` can succeed without the real C artifacts.
        return Ok(());
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS")?;
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH")?;
    let link_mode = resolve_link_mode(&target_os)?;
    let (lib_dir, archive_stem) = resolve_lib_dir(link_mode, &target_os, &target_arch)?;

    println!("cargo:rustc-link-search=native={}", lib_dir.display());

    if link_mode == LinkMode::Shared
        && matches!(target_os.as_str(), "linux" | "macos" | "ios" | "android")
    {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib_dir.display());
        emit_relative_rpath(&target_os);
        copy_unix_runtime_libs(&lib_dir, &target_os)?;
    }

    // For Android builds (e.g. via Tauri), copy .so files to the Tauri
    // Android project's jniLibs directory so Gradle bundles them into the APK.
    if target_os == "android" {
        copy_to_tauri_android_jnilibs(&lib_dir, &target_arch, archive_stem.as_deref())?;
    }

    // For iOS builds (e.g. via Tauri), copy the xcframework to the Tauri
    // project directory so Xcode can find it via bundle.ios.frameworks.
    if target_os == "ios" {
        copy_xcframework_to_tauri_project(&lib_dir, archive_stem.as_deref())?;
    }

    if link_mode == LinkMode::Shared && target_os == "windows" {
        copy_windows_runtime_dlls(&lib_dir)?;
    }

    match link_mode {
        LinkMode::Static => emit_static_link_directives(&target_os),
        LinkMode::Shared => emit_shared_link_directives(&target_os),
    }

    Ok(())
}

fn resolve_link_mode(target_os: &str) -> Result<LinkMode, DynError> {
    let static_enabled = env::var_os("CARGO_FEATURE_STATIC").is_some();
    let shared_enabled = env::var_os("CARGO_FEATURE_SHARED").is_some();

    if static_enabled && shared_enabled {
        return Err("Features `static` and `shared` cannot be enabled at the same time".into());
    }

    if shared_enabled {
        Ok(LinkMode::Shared)
    } else if target_os == "android" || target_os == "ios" {
        // Android and iOS only support shared linking.
        Ok(LinkMode::Shared)
    } else {
        Ok(LinkMode::Static)
    }
}

fn resolve_lib_dir(
    link_mode: LinkMode,
    target_os: &str,
    target_arch: &str,
) -> Result<(PathBuf, Option<String>), DynError> {
    if let Some(path) = env::var_os("SHERPA_ONNX_LIB_DIR") {
        // This explicit caller-trusted override bypasses archive verification.
        let path = PathBuf::from(path);
        if !path.is_dir() {
            return Err(format!(
                "SHERPA_ONNX_LIB_DIR does not exist or is not a directory: {}",
                path.display()
            )
            .into());
        }
        return Ok((path, None));
    }
    download_prebuilt_libs(link_mode, target_os, target_arch).map(|(p, s)| (p, Some(s)))
}

/// Return the download URL for a given archive.
fn download_url(archive_name: &str) -> String {
    // iOS xcframework archives live under the "xcframework" release tag;
    // everything else is under the versioned release tag.
    if archive_name.ends_with(".xcframework.zip") {
        format!("{XCFRAMEWORK_RELEASE_URL}/{archive_name}")
    } else {
        let version = env!("CARGO_PKG_VERSION");
        format!("{RELEASE_BASE_URL}/v{version}/{archive_name}")
    }
}

fn download_prebuilt_libs(
    link_mode: LinkMode,
    target_os: &str,
    target_arch: &str,
) -> Result<(PathBuf, String), DynError> {
    let archive_name = archive_name(link_mode, target_os, target_arch)?;
    let expected_sha256 = expected_archive_sha256(link_mode, target_os, target_arch)?;
    let archive_stem = archive_name
        .strip_suffix(".tar.bz2")
        .or_else(|| archive_name.strip_suffix(".xcframework.zip"))
        .unwrap_or(&archive_name);

    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let cache_root = target_dir_from_out_dir(&out_dir)?.join("sherpa-onnx-prebuilt");
    fs::create_dir_all(&cache_root)?;
    let extracted_root = out_dir.join("sherpa-onnx-prebuilt");
    fs::create_dir_all(&extracted_root)?;
    let extracted_dir = extracted_root.join(archive_stem);
    let lib_dir = extracted_dir.join("lib");

    // Serialize access to the shared archive cache and publication of each
    // per-build extraction. The advisory lock is released when the file closes.
    let cache_lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(cache_root.join(".cache.lock"))?;
    fs4::FileExt::lock(&cache_lock)?;

    if let Err(error) = cache_staging::prune_stale_staging_dirs(&extracted_root, &archive_stem) {
        eprintln!(
            "Could not prune stale sherpa-onnx staging directories in {}: {error}",
            extracted_root.display()
        );
    }

    let archive_path = cache_root.join(&archive_name);
    println!("cargo:rerun-if-changed={}", archive_path.display());
    let (cached_archive_is_valid, cached_archive_exists) = match fs::symlink_metadata(&archive_path)
    {
        Ok(metadata) if metadata.file_type().is_file() => {
            let actual_sha256 = archive_sha256(&archive_path)?;
            if actual_sha256 == expected_sha256 {
                (true, true)
            } else {
                eprintln!(
                    "Cached sherpa-onnx archive SHA-256 mismatch for {}: expected {}, got {}; it will be replaced if safe",
                    archive_path.display(),
                    expected_sha256,
                    actual_sha256
                );
                (false, true)
            }
        }
        Ok(_) => {
            return Err(format!(
                "Cached sherpa-onnx archive is not a regular file: {}",
                archive_path.display()
            )
            .into());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (false, false),
        Err(error) => return Err(error.into()),
    };

    if !cached_archive_is_valid {
        if let Some(local_archive_dir) = env::var_os("SHERPA_ONNX_ARCHIVE_DIR") {
            let local_archive_path = PathBuf::from(local_archive_dir).join(&archive_name);
            let local_archive_metadata = fs::metadata(&local_archive_path).map_err(|error| {
                format!(
                    "Could not inspect SHERPA_ONNX_ARCHIVE_DIR archive {}: {error}",
                    local_archive_path.display()
                )
            })?;
            if !local_archive_metadata.is_file() {
                return Err(format!(
                    "SHERPA_ONNX_ARCHIVE_DIR does not contain expected archive: {}",
                    local_archive_path.display()
                )
                .into());
            }

            if cached_archive_exists
                && archive_path::same_existing_path(&local_archive_path, &archive_path)?
            {
                return Err(format!(
                    "SHERPA_ONNX_ARCHIVE_DIR archive resolves to the corrupt generated cache entry; refusing to remove caller-owned archive {}",
                    local_archive_path.display()
                )
                .into());
            }

            verify_archive(&local_archive_path, expected_sha256)?;
            copy_file_atomically(&local_archive_path, &archive_path)?;
        } else {
            if cached_archive_exists {
                fs::remove_file(&archive_path)?;
            }
            let url = download_url(&archive_name);
            eprintln!("Downloading sherpa-onnx libs from {url}");

            let response = ureq::builder()
                .try_proxy_from_env(true)
                .build()
                .get(&url)
                .call()
                .map_err(|e| format!("Failed to download sherpa-onnx archive from {url}: {e}"))?;
            let mut reader = response.into_reader();
            write_reader_atomically(&mut reader, &archive_path)?;
        }

        if let Err(error) = verify_archive(&archive_path, expected_sha256) {
            let _ = fs::remove_file(&archive_path);
            return Err(error);
        }
    }

    let marker_path = extracted_dir.join(".sherpa-onnx-archive");
    let expected_marker = format!("{archive_name}\nsha256:{expected_sha256}\n");

    // The marker proves only which verified archive created this local
    // extraction. It does not verify extracted file contents. The extracted
    // directory is trusted local build cache; legacy unmarked entries are not.
    if lib_dir.is_dir()
        && fs::read_to_string(&marker_path).is_ok_and(|marker| marker == expected_marker)
    {
        return Ok((lib_dir, archive_stem.to_string()));
    }

    let staging_root =
        extracted_root.join(format!(".{archive_stem}.staging-{}", std::process::id()));
    match fs::symlink_metadata(&staging_root) {
        Ok(metadata) if metadata.file_type().is_dir() => fs::remove_dir_all(&staging_root)?,
        Ok(_) => {
            return Err(format!(
                "Sherpa-onnx extraction staging path is not a directory: {}",
                staging_root.display()
            )
            .into());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::create_dir_all(&staging_root)?;
    let staged_dir = staging_root.join(archive_stem);

    let unpack_result: Result<(), DynError> = (|| {
        if archive_name.ends_with(".xcframework.zip") {
            // iOS archives are plain zip files containing the xcframework.
            // Extract to extracted_dir so the xcframework ends up at
            // extracted_dir/<XcframeworkName>.xcframework/.
            let zip_file = File::open(&archive_path)?;
            let mut archive = zip::ZipArchive::new(zip_file).map_err(|e| {
                format!("Failed to open zip archive {}: {e}", archive_path.display())
            })?;
            archive
                .extract(&staging_root)
                .map_err(|e| format!("Failed to extract zip archive: {e}"))?;
        } else {
            let tar_file = File::open(&archive_path)?;
            let decoder = BzDecoder::new(tar_file);
            let mut archive = Archive::new(decoder);
            archive.unpack(&staging_root)?;
        }
        Ok(())
    })();
    if let Err(err) = unpack_result {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(format!(
            "Failed to unpack verified archive {}: {err}",
            archive_path.display()
        )
        .into());
    }

    if !staged_dir.join("lib").is_dir() {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(format!(
            "Verified archive did not contain the expected lib directory: {}",
            staged_dir.join("lib").display()
        )
        .into());
    }

    fs::write(staged_dir.join(".sherpa-onnx-archive"), &expected_marker)?;
    if extracted_dir.exists() {
        fs::remove_dir_all(&extracted_dir)?;
    }
    fs::rename(&staged_dir, &extracted_dir)?;
    let _ = fs::remove_dir_all(&staging_root);

    eprintln!("Downloaded sherpa-onnx libs to {}", extracted_dir.display());

    Ok((lib_dir, archive_stem.to_string()))
}

/// Map a Rust target architecture to the Android ABI directory name used
/// in the prebuilt jniLibs/ layout.
fn android_abi(target_arch: &str) -> &str {
    match target_arch {
        "aarch64" => "arm64-v8a",
        "arm" => "armeabi-v7a",
        "x86" => "x86",
        "x86_64" => "x86_64",
        _ => "arm64-v8a",
    }
}

fn archive_name(
    link_mode: LinkMode,
    target_os: &str,
    target_arch: &str,
) -> Result<String, DynError> {
    if env!("CARGO_PKG_VERSION") != "2.0.0" {
        return Err("Pinned sherpa-onnx archive hashes are valid only for version 2.0.0".into());
    }

    let version = env!("CARGO_PKG_VERSION");
    let name = match (link_mode, target_os, target_arch) {
        (LinkMode::Static, "macos", "x86_64") => {
            format!("sherpa-onnx-v{version}-osx-x64-static-lib.tar.bz2")
        }
        (LinkMode::Static, "macos", "aarch64") => {
            format!("sherpa-onnx-v{version}-osx-arm64-static-lib.tar.bz2")
        }
        _ => {
            return Err(format!(
                "Unsupported automatic sherpa-onnx archive target: os={target_os}, arch={target_arch}, link_mode={link_mode:?}; use a supported static macOS target or provide trusted SHERPA_ONNX_LIB_DIR"
            )
            .into());
        }
    };

    Ok(name)
}

fn expected_archive_sha256(
    link_mode: LinkMode,
    target_os: &str,
    target_arch: &str,
) -> Result<&'static str, DynError> {
    match (link_mode, target_os, target_arch) {
        (LinkMode::Static, "macos", "aarch64") => {
            Ok("5e5bdce1d7fc834857278d8bb26f878de6a55c7085e589ed1e41a00baca643ec")
        }
        (LinkMode::Static, "macos", "x86_64") => {
            Ok("a6096bb89cb92e071f5fca4a9a869f7251587b707dd52852adc1a8ad6ace9051")
        }
        _ => Err(format!(
            "No pinned sherpa-onnx SHA-256 for automatic target: os={target_os}, arch={target_arch}, link_mode={link_mode:?}"
        )
        .into()),
    }
}

fn verify_archive(path: &Path, expected_sha256: &str) -> Result<(), DynError> {
    let actual_sha256 = archive_sha256(path)?;
    if actual_sha256 != expected_sha256 {
        return Err(format!(
            "sherpa-onnx archive SHA-256 mismatch for {}: expected {}, got {}",
            path.display(),
            expected_sha256,
            actual_sha256
        )
        .into());
    }

    Ok(())
}

fn archive_sha256(path: &Path) -> Result<String, DynError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];

    loop {
        let bytes_read = file.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }

    let digest = hasher.finalize();
    let mut actual_sha256 = String::with_capacity(64);
    for byte in digest {
        actual_sha256.push(char::from(b"0123456789abcdef"[(byte >> 4) as usize]));
        actual_sha256.push(char::from(b"0123456789abcdef"[(byte & 0x0f) as usize]));
    }
    Ok(actual_sha256)
}

fn emit_shared_link_directives(target_os: &str) {
    println!("cargo:rustc-link-lib=dylib=sherpa-onnx-c-api");
    // The iOS shared-onnxruntime-static xcframework bundles onnxruntime
    // statically into the sherpa-onnx dylib, so no separate onnxruntime
    // dylib is needed.
    if target_os != "ios" {
        println!("cargo:rustc-link-lib=dylib=onnxruntime");
    }
}

fn emit_static_link_directives(target_os: &str) {
    for lib in SHERPA_ONNX_STATIC_LIBS {
        println!("cargo:rustc-link-lib=static={lib}");
    }

    match target_os {
        "linux" => {
            println!("cargo:rustc-link-lib=dylib=stdc++");
            println!("cargo:rustc-link-lib=dylib=m");
            println!("cargo:rustc-link-lib=dylib=pthread");
            println!("cargo:rustc-link-lib=dylib=dl");
        }
        "macos" | "ios" => {
            println!("cargo:rustc-link-lib=dylib=c++");
            println!("cargo:rustc-link-lib=framework=Foundation");
        }
        _ => {}
    }
}

fn target_dir_from_out_dir(out_dir: &Path) -> Result<PathBuf, DynError> {
    if let Ok(explicit_target_dir) = env::var("CARGO_TARGET_DIR") {
        return Ok(PathBuf::from(explicit_target_dir));
    }

    if let Some(target_dir) = out_dir
        .ancestors()
        .find(|path| path.file_name() == Some(OsStr::new("target")))
    {
        return Ok(target_dir.to_path_buf());
    }

    // Cargo also supports custom target directory names such as `.hull-target`.
    // In that case, recover the root from `<target-dir>/<triple?>/<profile>/build/.../out`.
    if let Some(build_dir) = out_dir
        .ancestors()
        .find(|path| path.file_name() == Some(OsStr::new("build")))
    {
        if let Some(target_dir) = build_dir.parent().and_then(Path::parent) {
            let is_target_triple = env::var("TARGET")
                .ok()
                .is_some_and(|target| target_dir.file_name() == Some(OsStr::new(&target)));
            if is_target_triple {
                if let Some(target_root) = target_dir.parent() {
                    return Ok(target_root.to_path_buf());
                }
            } else {
                return Ok(target_dir.to_path_buf());
            }
        }
    }

    Ok(out_dir.to_path_buf())
}

/// Find the Tauri project root (the directory containing `tauri.conf.json`)
/// by walking up from `OUT_DIR`.
///
/// Returns `None` if the directory cannot be determined (e.g., not a Tauri
/// project, or `CARGO_TARGET_DIR` points outside the project).
fn find_tauri_project_dir() -> Option<PathBuf> {
    let out_dir = PathBuf::from(env::var("OUT_DIR").ok()?);
    let target_dir = target_dir_from_out_dir(&out_dir).ok()?;
    let candidate = target_dir.parent()?;

    // Validate that this is actually a Tauri project directory.
    if candidate.join("tauri.conf.json").exists() {
        return Some(candidate.to_path_buf());
    }

    None
}

fn emit_relative_rpath(target_os: &str) {
    match target_os {
        "linux" | "android" => println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN"),
        "macos" | "ios" => println!("cargo:rustc-link-arg=-Wl,-rpath,@loader_path"),
        _ => {}
    }
}

fn profile_output_dirs() -> Result<[PathBuf; 2], DynError> {
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let profile = env::var("PROFILE")?;
    // Custom profiles (e.g. `[profile.android-dev] inherits = "dev"`) build into a directory named
    // after the profile while Cargo sets PROFILE=debug/release, so the name match fails. Fall back
    // to Cargo's fixed layout: <profile-dir>/build/<pkg>-<hash>/out.
    let profile_dir = out_dir
        .ancestors()
        .find(|path| path.file_name() == Some(OsStr::new(&profile)))
        .or_else(|| out_dir.ancestors().nth(3))
        .ok_or_else(|| {
            format!(
                "Could not locate Cargo profile directory from {}",
                out_dir.display()
            )
        })?
        .to_path_buf();

    Ok([profile_dir.clone(), profile_dir.join("examples")])
}

/// Copy Android .so files to the Tauri Android project's jniLibs directory
/// so that Gradle bundles them into the APK.
///
/// We need to find the Tauri project's `gen/android/` directory.  Since
/// `CARGO_MANIFEST_DIR` points to the *sherpa-onnx-sys* crate (not the Tauri
/// project), we walk up from `OUT_DIR` to locate the Tauri project root.
fn copy_to_tauri_android_jnilibs(
    lib_dir: &Path,
    target_arch: &str,
    archive_stem: Option<&str>,
) -> Result<(), DynError> {
    let abi = android_abi(target_arch);

    let jni_base_suffix = PathBuf::from("gen")
        .join("android")
        .join("app")
        .join("src")
        .join("main")
        .join("jniLibs");

    let mut candidates = Vec::new();
    if let Some(project_dir) = find_tauri_project_dir() {
        candidates.push(project_dir.join(&jni_base_suffix));
    }
    // Fallback: CARGO_MANIFEST_DIR (works for non-Tauri setups).
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        candidates.push(PathBuf::from(manifest_dir).join(&jni_base_suffix));
    }

    let tauri_jni_base = candidates.iter().find(|p| {
        // Check that the parent (main/) exists, meaning
        // `tauri android init` has been run.
        p.parent().map_or(false, |p| p.exists())
    });

    let tauri_jni_base = match tauri_jni_base {
        Some(p) => p,
        None => {
            eprintln!("Tauri jniLibs directory not found; skipping Android .so copy");
            return Ok(());
        }
    };

    let dest_dir = tauri_jni_base.join(abi);

    // Check if the .so files are already up-to-date.
    // When archive_stem is None (e.g. SHERPA_ONNX_LIB_DIR or crates.io),
    // trust whatever is already at dest_dir — don't re-copy.
    let version_file = dest_dir.join(".sherpa-onnx-version");
    if dest_dir.is_dir() {
        match archive_stem {
            Some(stem) => {
                if let Ok(prev) = fs::read_to_string(&version_file) {
                    if prev.trim() == stem {
                        eprintln!("Skipping Tauri Android .so copy: already up-to-date ({stem})");
                        return Ok(());
                    }
                }
            }
            None => {
                // Only skip if dest_dir has at least one .so file;
                // otherwise proceed with the copy to self-heal partial outputs.
                let has_so = fs::read_dir(&dest_dir)?.filter_map(|e| e.ok()).any(|e| {
                    e.path()
                        .file_name()
                        .and_then(OsStr::to_str)
                        .map_or(false, |n| n.contains(".so"))
                });
                if has_so {
                    eprintln!(
                        "Skipping Tauri Android .so copy: no archive stem but .so files present"
                    );
                    return Ok(());
                }
            }
        }
    }

    fs::create_dir_all(&dest_dir)?;

    let mut copied = 0;
    for entry in fs::read_dir(lib_dir)? {
        let entry = entry?;
        let path = entry.path();
        let is_so = path
            .file_name()
            .and_then(OsStr::to_str)
            .map(|name| name.contains(".so") && !name.contains("c++"))
            .unwrap_or(false);
        if !is_so {
            continue;
        }
        if let Some(file_name) = path.file_name() {
            let dest = dest_dir.join(file_name);
            fs::copy(&path, &dest)?;
            eprintln!("Copied {} -> {}", path.display(), dest.display());
            copied += 1;
        }
    }

    if copied > 0 {
        // Record the archive stem so we can skip re-copying on subsequent builds.
        if let Some(stem) = archive_stem {
            let _ = fs::write(&version_file, stem);
        }
        println!(
            "cargo:warning=Copied {copied} Android .so file(s) to Tauri jniLibs: {}",
            dest_dir.display()
        );
    }

    Ok(())
}

/// Copy the iOS xcframework to the Tauri project directory so that
/// Xcode can find it when linking.  `bundle.ios.frameworks` in
/// `tauri.conf.json` references the xcframework by name relative to the
/// project root.
///
/// Note: This runs during `cargo build` (inside Xcode's "Build Rust Code"
/// script phase), which is AFTER Xcode checks for xcframework existence.
/// For the very first build, the xcframework must already be present.
/// Use `setup-ios.sh` to download it before `cargo tauri ios init`.
fn copy_xcframework_to_tauri_project(
    lib_dir: &Path,
    archive_stem: Option<&str>,
) -> Result<(), DynError> {
    // lib_dir is something like
    //   target/.../sherpa-onnx-prebuilt/sherpa-onnx-v2.0.0-ios-shared-onnxruntime-static/lib
    // The xcframework sits next to lib/:
    //   .../sherpa-onnx.xcframework/
    let extracted_dir = lib_dir.parent().unwrap_or(lib_dir);

    let candidates = [
        extracted_dir
            .join("build-ios")
            .join("sherpa-onnx.xcframework"),
        extracted_dir.join("sherpa-onnx.xcframework"),
        extracted_dir.join("SherpaOnnxC.xcframework"),
    ];

    let xcframework = match candidates.iter().find(|p| p.is_dir()) {
        Some(p) => p,
        None => {
            eprintln!(
                "No xcframework found in {}; skipping Tauri iOS copy",
                extracted_dir.display()
            );
            return Ok(());
        }
    };

    // Navigate from OUT_DIR to the Tauri project root (src-tauri/).
    let project_dir = match find_tauri_project_dir() {
        Some(p) => p,
        None => {
            eprintln!("Tauri project directory not found; skipping iOS xcframework copy");
            return Ok(());
        }
    };

    // Destination: src-tauri/sherpa-onnx.xcframework
    let dest = project_dir.join("sherpa-onnx.xcframework");
    let version_file = project_dir.join(".sherpa-onnx-xcframework-version");

    // Check if the xcframework is already up-to-date.
    // When archive_stem is None (e.g. SHERPA_ONNX_LIB_DIR or crates.io),
    // trust whatever is already at dest — don't delete it.
    let needs_update = if dest.exists() {
        match archive_stem {
            Some(stem) => {
                fs::read_to_string(&version_file).map_or(true, |prev| prev.trim() != stem)
            }
            None => false,
        }
    } else {
        true
    };

    if needs_update {
        let _ = fs::remove_dir_all(&dest);
        eprintln!(
            "Copying sherpa-onnx.xcframework {} -> {}",
            xcframework.display(),
            dest.display()
        );
        copy_dir_recursively(xcframework, &dest)?;
        if let Some(stem) = archive_stem {
            let _ = fs::write(&version_file, stem);
        }
        println!(
            "cargo:warning=Copied sherpa-onnx.xcframework to {}",
            dest.display()
        );
    } else {
        eprintln!("Skipping Tauri iOS xcframework copy: already up-to-date");
    }

    Ok(())
}

/// Recursively copy a directory.
fn copy_dir_recursively(src: &Path, dst: &Path) -> Result<(), DynError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dest_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursively(&entry.path(), &dest_path)?;
        } else if ty.is_symlink() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                let target = fs::read_link(entry.path())?;
                symlink(&target, &dest_path)?;
            }
            #[cfg(not(unix))]
            {
                // On non-Unix, just copy the target file.
                fs::copy(entry.path(), &dest_path)?;
            }
        } else {
            fs::copy(entry.path(), &dest_path)?;
        }
    }
    Ok(())
}

fn copy_unix_runtime_libs(lib_dir: &Path, target_os: &str) -> Result<(), DynError> {
    let runtime_libs: Vec<PathBuf> = fs::read_dir(lib_dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .map(|name| match target_os {
                    "linux" | "android" => name.contains(".so"),
                    "macos" | "ios" => name.ends_with(".dylib"),
                    _ => false,
                })
                .unwrap_or(false)
        })
        .collect();

    if runtime_libs.is_empty() {
        return Err(format!("No shared runtime libraries found in {}", lib_dir.display()).into());
    }

    let mut copy_plan = Vec::<(PathBuf, OsString)>::new();
    let mut planned_names = HashSet::<OsString>::new();

    for lib in runtime_libs {
        if !lib.exists() {
            continue;
        }

        let lib_name = lib
            .file_name()
            .ok_or_else(|| format!("Invalid runtime library path: {}", lib.display()))?
            .to_os_string();

        let source = fs::canonicalize(&lib).unwrap_or(lib.clone());
        if planned_names.insert(lib_name.clone()) {
            copy_plan.push((source.clone(), lib_name));
        }

        if let Some(source_name) = source.file_name() {
            let source_name = source_name.to_os_string();
            if planned_names.insert(source_name.clone()) {
                copy_plan.push((source.clone(), source_name));
            }
        }
    }

    if copy_plan.is_empty() {
        return Err(format!(
            "No usable shared runtime libraries found in {}",
            lib_dir.display()
        )
        .into());
    }

    for dest_dir in profile_output_dirs()? {
        fs::create_dir_all(&dest_dir)?;
        for (source, dest_name) in &copy_plan {
            let dest = dest_dir.join(dest_name);
            fs::copy(source, &dest)?;
        }
    }

    Ok(())
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut temp_name = path
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_else(|| OsString::from("tmp"));
    temp_name.push(".part");
    path.with_file_name(temp_name)
}

fn copy_file_atomically(src: &Path, dst: &Path) -> Result<(), DynError> {
    let temp_path = temp_path_for(dst);
    if temp_path.exists() {
        let _ = fs::remove_file(&temp_path);
    }
    fs::copy(src, &temp_path)?;
    fs::rename(&temp_path, dst)?;
    Ok(())
}

fn write_reader_atomically(reader: &mut dyn io::Read, dst: &Path) -> Result<(), DynError> {
    let temp_path = temp_path_for(dst);
    if temp_path.exists() {
        let _ = fs::remove_file(&temp_path);
    }

    {
        let mut file = File::create(&temp_path)?;
        io::copy(reader, &mut file)?;
        file.sync_all()?;
    }

    fs::rename(&temp_path, dst)?;
    Ok(())
}

fn copy_windows_runtime_dlls(lib_dir: &Path) -> Result<(), DynError> {
    let dlls: Vec<PathBuf> = fs::read_dir(lib_dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension() == Some(OsStr::new("dll")))
        .collect();

    if dlls.is_empty() {
        println!(
            "cargo:warning=No runtime DLLs found in {}",
            lib_dir.display()
        );
        return Ok(());
    }

    let [profile_dir, examples_dir] = profile_output_dirs()?;
    for dest_dir in [profile_dir.clone(), examples_dir] {
        fs::create_dir_all(&dest_dir)?;
        for dll in &dlls {
            let dest = dest_dir.join(
                dll.file_name()
                    .ok_or_else(|| format!("Invalid DLL path: {}", dll.display()))?,
            );
            fs::copy(dll, &dest)?;
        }
    }

    println!(
        "cargo:warning=Copied Windows runtime DLLs to {} and {}/examples",
        profile_dir.display(),
        profile_dir.display()
    );

    Ok(())
}
