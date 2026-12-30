//! Static-link build: fetch the SHA-256 pinned prebuilt archive, unpack it, emit link flags.

use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use bzip2::read::BzDecoder;
use sha2::{Digest, Sha256};
use tar::Archive;

type DynError = Box<dyn Error>;

const VERSION: &str = "2.0.4";
const STATIC_LIBS: &[&str] = &[
    "sherpa-onnx-c-api",
    "sherpa-onnx-core",
    "kaldi-hmm-gmm-core",
    "kaldi-native-io-core",
    "kaldi-decoder-core",
    "sherpa-onnx-kaldifst-core",
    "sherpa-onnx-fstfar",
    "sherpa-onnx-fstlookahead",
    "sherpa-onnx-fstngram",
    "sherpa-onnx-fst",
    "kaldi-native-fbank-core",
    "kissfft-float",
    "onnxruntime",
    "ssentencepiece_core",
    "utf8proc",
];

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
        return Ok(());
    }

    let lib_dir = match env::var_os("SHERPA_ONNX_LIB_DIR") {
        // Caller-trusted override: bypasses archive verification.
        Some(path) => PathBuf::from(path),
        None => download_prebuilt_libs()?,
    };
    if !lib_dir.is_dir() {
        return Err(format!(
            "sherpa-onnx lib dir is not a directory: {}",
            lib_dir.display()
        )
        .into());
    }

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    for lib in STATIC_LIBS {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    if env::var("CARGO_CFG_TARGET_OS")? == "macos" {
        println!("cargo:rustc-link-lib=dylib=c++");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
    Ok(())
}

/// Returns the archive name and its pinned SHA-256 for the target being built.
fn pinned_archive() -> Result<(String, &'static str), DynError> {
    let os = env::var("CARGO_CFG_TARGET_OS")?;
    let arch = env::var("CARGO_CFG_TARGET_ARCH")?;
    match (os.as_str(), arch.as_str()) {
        ("macos", "aarch64") => Ok((
            format!("sherpa-onnx-v{VERSION}-osx-arm64-static-lib.tar.bz2"),
            "9ad41dac6b0dec78a6750a494eb596c9eadce91e0f232bfe1b361b1ced7cd25e",
        )),
        ("macos", "x86_64") => Ok((
            format!("sherpa-onnx-v{VERSION}-osx-x64-static-lib.tar.bz2"),
            "70a47de34c8a1708d80720940b3f197fefef690fd6837e1cbb1772527041a9a2",
        )),
        ("windows", "x86_64") if env::var("CARGO_CFG_TARGET_ENV")?.as_str() == "msvc" => {
            let static_crt = env::var("CARGO_CFG_TARGET_FEATURE")?
                .split(',')
                .any(|feature| feature == "crt-static");
            if static_crt {
                Ok((
                    format!("sherpa-onnx-v{VERSION}-win-x64-static-MT-Release-lib.tar.bz2"),
                    "e20324f24f74efd6977b7b17bd21f0304e019c49f57f03fc81b40302c29a2be3",
                ))
            } else {
                Ok((
                    format!("sherpa-onnx-v{VERSION}-win-x64-static-MD-Release-lib.tar.bz2"),
                    "c9afb449c896c823fe29fb46d1a7e05fb064258547b3496ad227fad9f8ddaf07",
                ))
            }
        }
        _ => Err(format!(
            "no pinned sherpa-onnx archive for os={os}, arch={arch}; set SHERPA_ONNX_LIB_DIR to a trusted build"
        )
        .into()),
    }
}

fn download_prebuilt_libs() -> Result<PathBuf, DynError> {
    let (archive_name, expected_sha256) = pinned_archive()?;
    let stem = archive_name
        .strip_suffix(".tar.bz2")
        .unwrap_or(&archive_name);

    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let cache_root = target_dir_from_out_dir(&out_dir).join("sherpa-onnx-prebuilt");
    fs::create_dir_all(&cache_root)?;
    let archive_path = cache_root.join(&archive_name);
    println!("cargo:rerun-if-changed={}", archive_path.display());

    let cached_is_valid = archive_path.is_file() && sha256_hex(&archive_path)? == expected_sha256;
    if !cached_is_valid {
        let part = archive_path.with_extension("bz2.part");
        match env::var_os("SHERPA_ONNX_ARCHIVE_DIR") {
            Some(dir) => {
                fs::copy(PathBuf::from(dir).join(&archive_name), &part)?;
            }
            None => {
                let url = format!(
                    "https://github.com/k2-fsa/sherpa-onnx/releases/download/v{VERSION}/{archive_name}"
                );
                eprintln!("Downloading sherpa-onnx libs from {url}");
                // ureq reads the proxy environment variables by default.
                let response = ureq::get(&url)
                    .call()
                    .map_err(|e| format!("Failed to download {url}: {e}"))?;
                io::copy(
                    &mut response.into_body().into_reader(),
                    &mut File::create(&part)?,
                )?;
            }
        }
        let actual = sha256_hex(&part)?;
        if actual != expected_sha256 {
            let _ = fs::remove_file(&part);
            return Err(format!(
                "sherpa-onnx archive SHA-256 mismatch for {archive_name}: expected {expected_sha256}, got {actual}"
            )
            .into());
        }
        fs::rename(&part, &archive_path)?;
    }

    // Extraction lives in this build's private OUT_DIR; the archive was verified above.
    let extracted = out_dir.join("sherpa-onnx-prebuilt");
    let lib_dir = extracted.join(stem).join("lib");
    if extracted.exists() {
        fs::remove_dir_all(&extracted)?;
    }
    Archive::new(BzDecoder::new(File::open(&archive_path)?)).unpack(&extracted)?;
    Ok(lib_dir)
}

fn sha256_hex(path: &Path) -> Result<String, DynError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Shared across profiles so the archive downloads once. OUT_DIR is
/// `<target-dir>/[<triple>/]<profile>/build/<pkg>/<hash>/out`.
fn target_dir_from_out_dir(out_dir: &Path) -> PathBuf {
    match env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => out_dir.ancestors().nth(5).unwrap_or(out_dir).to_path_buf(),
    }
}
