use super::*;
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn publisher_pin_requires_exact_hex_length() {
    use crate::update::windows_manifest::publisher_pin;

    assert_eq!(publisher_pin(&"A1".repeat(32)).unwrap(), [0xa1; 32]);
    for invalid in [
        String::new(),
        "a".repeat(63),
        "à".repeat(32),
        "g".repeat(64),
    ] {
        assert!(publisher_pin(&invalid).is_err());
    }
}

#[tokio::test]
async fn windows_discovery_authenticates_the_published_manifest_and_checksum() {
    let tag = "v0.1.0-alpha.6";
    let archive = UpdatePlatform::WindowsX64.archive_name(tag);
    let checksum = "a".repeat(64);
    let document = serde_json::json!({
        "schema": 1,
        "product": "hull",
        "platform": "windows-x64",
        "version": tag,
        "archive": archive,
        "archive_bytes": 8192,
        "sha256": checksum,
    })
    .to_string();
    let key_doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(key_doc.as_ref()).unwrap();
    let pin: [u8; 32] = key.public_key().as_ref().try_into().unwrap();

    for case in ["valid", "wrong signature", "wrong checksum"] {
        let mut update = select_update(
            "v0.1.0-alpha.5",
            vec![windows_release(tag, true)],
            UpdatePlatform::WindowsX64,
        )
        .unwrap()
        .unwrap();

        let signed = if case == "wrong signature" {
            b"a different manifest".as_slice()
        } else {
            document.as_bytes()
        };
        let sig = key.sign(signed).as_ref().to_vec();
        let digest = if case == "wrong checksum" {
            "b".repeat(64)
        } else {
            checksum.clone()
        };
        let responses = [
            ("/windows-release.json", document.as_bytes().to_vec()),
            ("/windows-release.sig", sig),
            (
                "/SHA256SUMS.txt",
                format!("{digest}  {archive}\n").into_bytes(),
            ),
        ];
        let (endpoint, fixture) = serve_assets(responses).await;
        update.checksums_url = format!("{endpoint}SHA256SUMS.txt");
        let result = verify_windows_release(&client().unwrap(), &update, &endpoint, &pin).await;
        tokio::time::timeout(Duration::from_secs(2), fixture)
            .await
            .unwrap()
            .unwrap();
        match case {
            "valid" => assert!(result.is_ok(), "{result:?}"),
            "wrong signature" => assert!(matches!(result, Err(UpdateError::SignatureInvalid(_)))),
            "wrong checksum" => assert!(matches!(result, Err(UpdateError::ChecksumMismatch))),
            _ => unreachable!(),
        }
    }
}

async fn serve_assets<'a>(
    assets: impl IntoIterator<Item = (&'a str, Vec<u8>)>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let mut responses = assets
        .into_iter()
        .map(|(path, body)| (path.to_owned(), body))
        .collect::<std::collections::HashMap<_, _>>();
    let fixture = tokio::spawn(async move {
        while !responses.is_empty() {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
                assert!(request.len() < 4096);
            }
            let path = std::str::from_utf8(&request)
                .unwrap()
                .split_ascii_whitespace()
                .nth(1)
                .unwrap();
            let body = responses
                .remove(path)
                .expect("expected one request per asset");
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.write_all(&body).await.unwrap();
        }
    });
    (endpoint, fixture)
}

#[tokio::test]
async fn signed_windows_download_discards_or_publishes_without_touching_installed_files() {
    use crate::update::windows_stage::stage_with_publisher;
    use std::io::{Cursor, Write as _};

    let tag = "v0.1.0-alpha.6";
    let archive_name = UpdatePlatform::WindowsX64.archive_name(tag);
    let key_doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(key_doc.as_ref()).unwrap();
    let pin = key.public_key().as_ref().try_into().unwrap();
    let fixture_root = tempfile::tempdir().unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let executable_names = [
        "hull-app.exe",
        "hull.exe",
        "hull-updater.exe",
        "cua-driver/cua-driver.exe",
        "cua-driver/cua-driver-uia.exe",
        "cua-driver/cua-cursor-theme.exe",
    ];
    for name in executable_names.iter().copied().chain([
        "cua-driver/LICENSE",
        "cua-driver/THIRD_PARTY_NOTICES.md",
        "licenses/hound-3.5.1.txt",
        "LICENSE",
        "README.txt",
    ]) {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(name.as_bytes()).unwrap();
    }
    zip.start_file("SHA256SUMS.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    for name in executable_names {
        let hash = hull_core::ContentHash::sha256(name.as_bytes());
        write!(zip, "{hash}  {name}\n").unwrap();
    }
    let archive = zip.finish().unwrap().into_inner();
    let digest = hull_core::ContentHash::sha256(&archive);
    let document = serde_json::json!({
        "schema": 1, "product": "hull", "platform": "windows-x64", "version": tag,
        "archive": archive_name, "archive_bytes": archive.len(), "sha256": digest.as_str(),
    })
    .to_string();
    let signature = key.sign(document.as_bytes()).as_ref().to_vec();

    for (tamper, publish) in [(false, false), (false, true), (true, false)] {
        let install = fixture_root.path().join(if tamper {
            "rejected"
        } else if publish {
            "published"
        } else {
            "discarded"
        });
        let installed = install.join("installed");
        let guard = hull_store::prepare_data_root(&install).unwrap();
        std::fs::create_dir(&installed).unwrap();
        std::fs::write(installed.join("hull-app.exe"), b"original").unwrap();
        drop(guard);

        let mut data = archive.clone();
        if tamper {
            data[0] ^= 1;
        }
        let archive_path = format!("/{archive_name}");
        let (endpoint, fixture) = serve_assets([
            ("/windows-release.json", document.as_bytes().to_vec()),
            ("/windows-release.sig", signature.clone()),
            (
                "/SHA256SUMS.txt",
                format!("{digest}  {archive_name}\n").into_bytes(),
            ),
            (&archive_path, data),
        ])
        .await;
        let mut update = select_update(
            "v0.1.0-alpha.5",
            vec![windows_release(tag, true)],
            UpdatePlatform::WindowsX64,
        )
        .unwrap()
        .unwrap();
        update.archive_url = format!("{endpoint}{archive_name}");
        update.checksums_url = format!("{endpoint}SHA256SUMS.txt");
        let (progress, bytes) = tokio::sync::watch::channel(DownloadProgress::default());
        let result = stage_with_publisher(
            &client().unwrap(),
            &update,
            &install,
            &progress,
            &endpoint,
            &pin,
        )
        .await;
        tokio::time::timeout(Duration::from_secs(2), fixture)
            .await
            .unwrap()
            .unwrap();
        if tamper {
            assert!(matches!(result, Err(UpdateError::ChecksumMismatch)));
        } else {
            let staged = result.unwrap();
            assert_eq!(
                staged.candidate_hash(),
                &hull_core::ContentHash::sha256(b"hull-app.exe")
            );
            let payload = staged.payload().to_owned();
            assert_eq!(
                std::fs::read(payload.join("hull-app.exe")).unwrap(),
                b"hull-app.exe"
            );
            assert_eq!(
                *bytes.borrow(),
                DownloadProgress {
                    received: archive.len() as u64,
                    total: Some(archive.len() as u64)
                }
            );
            if publish {
                let transaction =
                    crate::update::windows_transaction::Transaction::open(&install).unwrap();
                transaction.publish_verified_staging(staged).unwrap();
                assert_eq!(
                    std::fs::read(install.join("staged/hull-app.exe")).unwrap(),
                    b"hull-app.exe"
                );
            } else {
                drop(staged);
            }
            assert!(!payload.exists());
        }
        assert_eq!(
            std::fs::read(installed.join("hull-app.exe")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read_dir(&install).unwrap().count(),
            if publish { 3 } else { 1 }
        );
    }
}
