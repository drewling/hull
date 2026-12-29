use super::*;
use bzip2::{Compression, write::BzEncoder};
use futures_util::stream::poll_fn;
use std::io;
use std::{
    sync::Arc,
    task::{Context, Poll},
};
use tar::{Builder, Header};
use tokio::sync::Notify;

fn fixture_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let encoder = BzEncoder::new(Vec::new(), Compression::fast());
    let mut builder = Builder::new(encoder);
    for (name, contents) in files {
        let path = format!("{MODEL_ARCHIVE_DIRECTORY}/{name}");
        let mut header = Header::new_gnu();
        header.set_size(u64::try_from(contents.len()).expect("fixture size fits u64"));
        header.set_mode(0o600);
        header.set_cksum();
        builder
            .append_data(&mut header, path, *contents)
            .expect("append fixture entry");
    }
    builder
        .into_inner()
        .expect("finish tar archive")
        .finish()
        .expect("finish bzip archive")
}

#[test]
fn extracts_only_complete_allowlisted_model_files() {
    let directory = tempfile::tempdir().expect("temp dir");
    let archive_path = directory.path().join("model.tar.bz2");
    let mut files: Vec<(&str, &[u8])> = MODEL_FILES.map(|name| (name, &b"model"[..])).to_vec();
    files.push(("extra.txt", b"ignored"));
    fs::write(&archive_path, fixture_archive(&files)).expect("write archive");
    let without_weights = directory.path().join("without-weights");
    fs::create_dir(&without_weights).expect("create staging");
    assert!(matches!(
        extract_archive(&archive_path, &without_weights, &CancellationToken::new()),
        Err(VoiceError::InvalidArchive)
    ));
    files.push((ENCODER_WEIGHTS, b"weights"));
    fs::write(&archive_path, fixture_archive(&files)).expect("write archive");
    let staging = directory.path().join("staging");
    fs::create_dir(&staging).expect("create staging");

    extract_archive(&archive_path, &staging, &CancellationToken::new())
        .expect("extract model fixture");
    assert!(model_files_are_complete(&staging));
    assert!(staging.join(ENCODER_WEIGHTS).exists());
    assert!(!staging.join("extra.txt").exists());
}

#[test]
fn a_weighted_model_without_its_weights_is_incomplete() {
    let directory = tempfile::tempdir().expect("model directory");
    write_model(directory.path(), &MODEL_FILES, b"model");
    fs::write(directory.path().join(WEIGHTED_MODEL_MARKER), []).expect("write marker");
    assert!(!model_files_are_complete(directory.path()));
    fs::write(directory.path().join(ENCODER_WEIGHTS), b"weights").expect("write weights");
    assert!(model_files_are_complete(directory.path()));
}

#[tokio::test]
async fn download_progress_is_cumulative_and_bounded_by_the_pinned_total() {
    for (total, chunk_sizes, expected) in [(10, [3, 4], [3, 7]), (5, [4, 4], [4, 5])] {
        let (progress, mut seen) = watch::channel(InstallPhase::Downloading { bytes: 0 });
        let chunks = futures_util::stream::iter(
            chunk_sizes
                .into_iter()
                .map(|size| Ok::<_, VoiceError>(vec![0_u8; size])),
        );
        let mut stream = std::pin::pin!(with_progress(chunks, Some(&progress), total));

        for (index, expected_bytes) in expected.into_iter().enumerate() {
            stream
                .next()
                .await
                .unwrap_or_else(|| panic!("chunk {} is present", index + 1))
                .expect("chunk is accepted");
            assert_eq!(
                *seen.borrow_and_update(),
                InstallPhase::Downloading {
                    bytes: expected_bytes
                }
            );
        }
    }
}

#[tokio::test]
async fn complete_local_model_is_kept_without_a_network_request() {
    let artifact_root = tempfile::tempdir().expect("artifact root");
    let model = artifact_root
        .path()
        .join(VOICE_DIRECTORY)
        .join(MODEL_DIRECTORY);
    fs::create_dir_all(&model).expect("create model directory");
    for name in MODEL_FILES {
        fs::write(model.join(name), b"existing model data").expect("write model file");
    }

    let installed = install_voice_model(artifact_root.path(), CancellationToken::new(), None)
        .await
        .expect("reuse installed model");

    assert!(!installed);
    assert_eq!(
        fs::read(model.join(MODEL_FILES[0])).expect("read existing file"),
        b"existing model data"
    );
}

fn write_model(directory: &Path, names: &[&str], content: &[u8]) {
    fs::create_dir_all(directory).expect("create model directory");
    for name in names {
        fs::write(directory.join(name), content).expect("write model file");
    }
}

#[test]
fn a_verified_model_replaces_whatever_is_in_its_place_without_following_links() {
    let root = tempfile::tempdir().expect("temporary directory");
    let elsewhere = root.path().join("elsewhere");
    write_model(&elsewhere, &MODEL_FILES, b"external");
    for (case, existing) in ["nothing", "partial", "file", "link"].iter().enumerate() {
        let voice_root = root.path().join(existing);
        let (staging, destination) = (voice_root.join("staging"), voice_root.join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        match case {
            1 => write_model(&destination, &MODEL_FILES[..1], b"old"),
            2 => fs::write(&destination, b"not a folder").expect("write plain file"),
            3 => {
                #[cfg(unix)]
                let link = std::os::unix::fs::symlink(&elsewhere, &destination);
                #[cfg(windows)]
                let link = std::os::windows::fs::symlink_dir(&elsewhere, &destination);
                #[cfg(windows)]
                // ERROR_PRIVILEGE_NOT_HELD: this host requires Developer Mode or elevation.
                if link
                    .as_ref()
                    .is_err_and(|error| error.raw_os_error() == Some(1314))
                {
                    continue;
                }
                link.expect("create symlink");
            }
            _ => {}
        }
        assert!(!model_files_are_complete(&destination), "{existing}");
        promote_verified_model(&staging, &destination, &voice_root).expect(existing);
        assert!(model_files_are_complete(&destination), "{existing}");
        assert_eq!(
            fs::read_dir(&voice_root).expect("read root").count(),
            1,
            "the old one is gone: {existing}"
        );
    }
    assert_eq!(
        fs::read(elsewhere.join(MODEL_FILES[0])).expect("link target kept"),
        b"external"
    );
}

#[test]
fn a_failed_promotion_keeps_the_old_folder() {
    let root = tempfile::tempdir().expect("temporary directory");
    let destination = root.path().join("model");
    write_model(&destination, &MODEL_FILES[..1], b"old");
    let missing_staging = root.path().join("staging");
    assert!(matches!(
        promote_verified_model(&missing_staging, &destination, root.path()),
        Err(VoiceError::Io(_))
    ));
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("restored"),
        b"old"
    );
    assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 1);
}

#[tokio::test]
async fn canceled_download_removes_partial_archive() {
    let directory = tempfile::tempdir().expect("artifact root");
    let archive = NamedTempFile::new_in(directory.path()).expect("partial archive");
    let archive_path = archive.path().to_path_buf();
    let cancellation = CancellationToken::new();
    let waiting_for_stream = Arc::new(Notify::new());
    let task_cancellation = cancellation.clone();
    let task_waiting = waiting_for_stream.clone();

    let install = tokio::spawn(async move {
        let mut output = tokio::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(archive.path())
            .await
            .expect("open partial archive");
        let mut sent_chunk = false;
        let stream = poll_fn(move |_context: &mut Context<'_>| {
            if sent_chunk {
                task_waiting.notify_one();
                Poll::Pending
            } else {
                sent_chunk = true;
                Poll::Ready(Some(Ok::<_, VoiceError>(b"partial".to_vec())))
            }
        });
        let result = write_archive_stream(
            stream,
            &mut output,
            &task_cancellation,
            100,
            "not-the-partial-hash",
        )
        .await;
        drop(output);
        drop(archive);
        result
    });

    waiting_for_stream.notified().await;
    cancellation.cancel();
    assert!(matches!(
        install.await.expect("installer task"),
        Err(VoiceError::Cancelled)
    ));
    assert!(!archive_path.exists());
}

#[tokio::test]
async fn canceled_blocking_extraction_removes_staging_directory() {
    struct CancelAfterFirstRead(CancellationToken, bool);

    impl Read for CancelAfterFirstRead {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.1 {
                return Ok(0);
            }
            self.1 = true;
            let count = buffer.len().min(8);
            buffer[..count].fill(b'x');
            self.0.cancel();
            Ok(count)
        }
    }

    let directory = tempfile::tempdir().expect("artifact root");
    let staging = TempDir::new_in(directory.path()).expect("staging directory");
    let staging_path = staging.path().to_path_buf();
    let cancellation = CancellationToken::new();
    let worker_cancellation = cancellation.clone();

    let (result, worker_staging_path) = tokio::task::spawn_blocking(move || {
        let staging_path = staging.path().to_path_buf();
        let result = (|| {
            let mut output = File::create(staging.path().join("encoder.int8.onnx"))?;
            copy_cancellable(
                &mut CancelAfterFirstRead(worker_cancellation, false),
                &mut output,
                &cancellation,
            )?;
            Ok::<(), VoiceError>(())
        })();
        drop(staging);
        (result, staging_path)
    })
    .await
    .expect("extraction worker");

    assert!(matches!(result, Err(VoiceError::Cancelled)));
    assert_eq!(worker_staging_path, staging_path);
    assert!(!staging_path.exists());
}

#[tokio::test]
async fn canceled_staging_worker_drops_its_tempdir() {
    let directory = tempfile::tempdir().expect("artifact root");
    let archive_path = directory.path().join("partial.tar.bz2");
    fs::write(&archive_path, b"partial archive").expect("write archive");
    let staging = TempDir::new_in(directory.path()).expect("staging directory");
    let staging_path = staging.path().to_path_buf();
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    let result = extract_to_staging(archive_path, staging, cancellation).await;

    assert!(matches!(result, Err(VoiceError::Cancelled)));
    assert!(!staging_path.exists());
}

#[tokio::test]
async fn a_download_that_does_not_match_the_pinned_hash_is_rejected() {
    let directory = tempfile::tempdir().expect("artifact root");
    let mut output = tokio::fs::File::create(directory.path().join("model.tar.bz2"))
        .await
        .expect("create archive");
    let chunks = futures_util::stream::iter([Ok::<_, VoiceError>(b"untrusted".to_vec())]);
    let result = write_archive_stream(
        chunks,
        &mut output,
        &CancellationToken::new(),
        9,
        MODEL_ARCHIVE_SHA256,
    )
    .await;
    assert!(matches!(result, Err(VoiceError::ChecksumMismatch)));
}
