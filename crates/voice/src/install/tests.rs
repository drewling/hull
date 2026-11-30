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
fn checksum_failure_precedes_archive_extraction() {
    let directory = tempfile::tempdir().expect("temp dir");
    let archive_path = directory.path().join("model.tar.bz2");
    fs::write(&archive_path, b"untrusted bytes").expect("write archive");
    let staging = directory.path().join("staging");
    fs::create_dir(&staging).expect("create staging");

    assert!(matches!(
        extract_archive(
            &archive_path,
            &staging,
            MODEL_ARCHIVE_SHA256,
            MODEL_DOWNLOAD_BYTES,
            &CancellationToken::new(),
        ),
        Err(VoiceError::ChecksumMismatch)
    ));
    assert_eq!(fs::read_dir(staging).expect("read staging").count(), 0);
}

#[test]
fn extracts_only_complete_allowlisted_model_files() {
    let directory = tempfile::tempdir().expect("temp dir");
    let archive_path = directory.path().join("model.tar.bz2");
    let archive = fixture_archive(&[
        (MODEL_FILES[0], b"encoder"),
        (MODEL_FILES[1], b"decoder"),
        (MODEL_FILES[2], b"joiner"),
        (MODEL_FILES[3], b"tokens"),
        ("extra.txt", b"ignored"),
    ]);
    fs::write(&archive_path, archive).expect("write archive");
    let digest = digest_hex(Sha256::digest(
        fs::read(&archive_path).expect("read archive"),
    ));
    let size = fs::metadata(&archive_path).expect("archive metadata").len();
    let staging = directory.path().join("staging");
    fs::create_dir(&staging).expect("create staging");

    extract_archive(
        &archive_path,
        &staging,
        &digest,
        size,
        &CancellationToken::new(),
    )
    .expect("extract model fixture");
    assert!(model_files_are_complete(&staging));
    assert!(!staging.join("extra.txt").exists());
}

#[tokio::test]
async fn download_progress_is_cumulative_across_chunks() {
    let (progress, mut seen) = watch::channel(InstallPhase::Downloading { bytes: 0 });
    let chunks =
        futures_util::stream::iter([Ok::<_, VoiceError>(vec![0_u8; 3]), Ok(vec![0_u8; 4])]);
    let mut stream = std::pin::pin!(with_progress(chunks, Some(&progress), 10));

    stream.next().await.expect("first chunk").expect("ok");
    assert_eq!(
        *seen.borrow_and_update(),
        InstallPhase::Downloading { bytes: 3 }
    );
    stream.next().await.expect("second chunk").expect("ok");
    assert_eq!(
        *seen.borrow_and_update(),
        InstallPhase::Downloading { bytes: 7 }
    );
}

#[tokio::test]
async fn download_progress_never_passes_the_pinned_total() {
    let (progress, mut seen) = watch::channel(InstallPhase::Downloading { bytes: 0 });
    let chunks =
        futures_util::stream::iter([Ok::<_, VoiceError>(vec![0_u8; 4]), Ok(vec![0_u8; 4])]);
    let mut stream = std::pin::pin!(with_progress(chunks, Some(&progress), 5));

    stream.next().await.expect("first chunk").expect("ok");
    assert_eq!(
        *seen.borrow_and_update(),
        InstallPhase::Downloading { bytes: 4 }
    );
    stream.next().await.expect("oversized chunk").expect("ok");
    assert_eq!(
        *seen.borrow_and_update(),
        InstallPhase::Downloading { bytes: 5 },
        "an oversized chunk is rejected later, so progress stops at the total"
    );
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
fn linked_model_directory_or_required_file_is_not_installed_or_replaced() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().expect("temporary directory");
    let target = root.path().join("target");
    write_model(&target, &MODEL_FILES, b"keep");

    let linked_root = root.path().join("linked-root");
    let linked_directory = model_directory(&linked_root);
    fs::create_dir_all(linked_directory.parent().expect("model parent")).expect("create parent");
    symlink(&target, &linked_directory).expect("link model directory");
    assert!(!model_installed(&linked_root));
    assert_eq!(model_state(&linked_root), Some(ModelState::Foreign));
    assert!(matches!(
        model_already_installed(&linked_directory),
        Err(VoiceError::IncompleteInstallation)
    ));

    let file_root = root.path().join("file-root");
    let directory = model_directory(&file_root);
    write_model(&directory, &MODEL_FILES[1..], b"keep");
    symlink(target.join(MODEL_FILES[0]), directory.join(MODEL_FILES[0])).expect("link model file");
    assert!(!model_installed(&file_root));
    assert_eq!(model_state(&file_root), Some(ModelState::Foreign));
    assert!(matches!(
        model_already_installed(&directory),
        Err(VoiceError::IncompleteInstallation)
    ));
    assert!(
        fs::symlink_metadata(&linked_directory)
            .expect("directory link retained")
            .file_type()
            .is_symlink()
    );
    assert!(
        fs::symlink_metadata(directory.join(MODEL_FILES[0]))
            .expect("file link retained")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read(target.join(MODEL_FILES[0])).expect("target unchanged"),
        b"keep"
    );
}

#[test]
fn verified_model_replaces_an_incomplete_managed_one() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    write_model(&destination, &MODEL_FILES[..1], b"old");
    fs::write(destination.join("NOTICE.txt"), ATTRIBUTION).expect("Hull's own notice");
    assert!(promote_verified_model(&staging, &destination, root.path()).expect("promote"));
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[1])).expect("new file"),
        b"new"
    );
    let leftovers = fs::read_dir(root.path()).expect("read root").count();
    assert_eq!(leftovers, 1, "the old incomplete files are gone");
}

#[test]
fn a_model_another_installer_completed_is_never_replaced() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    write_model(&destination, &MODEL_FILES, b"theirs");
    // Straight into the aside-and-inspect step, as if the directory completed after our check.
    assert!(!replace_incomplete_model(&staging, &destination, root.path()).expect("replace"));
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("kept"),
        b"theirs"
    );
    assert!(staging.exists(), "our verified copy is left for cleanup");
}

#[test]
fn unmanaged_files_symlinks_and_plain_files_are_left_alone() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    write_model(&destination, &MODEL_FILES[..1], b"old");
    fs::write(destination.join("mine.txt"), b"keep").expect("write extra file");
    assert!(matches!(
        promote_verified_model(&staging, &destination, root.path()),
        Err(VoiceError::IncompleteInstallation)
    ));
    assert_eq!(
        fs::read(destination.join("mine.txt")).expect("extra file"),
        b"keep"
    );
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("old file"),
        b"old"
    );

    let elsewhere = root.path().join("elsewhere");
    write_model(&elsewhere, &MODEL_FILES[..1], b"external");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&elsewhere, &link).expect("create symlink");
    assert!(matches!(
        promote_verified_model(&staging, &link, root.path()),
        Err(VoiceError::IncompleteInstallation)
    ));
    assert_eq!(
        fs::read(elsewhere.join(MODEL_FILES[0])).expect("external"),
        b"external"
    );

    let file = root.path().join("file");
    fs::write(&file, b"not a directory").expect("write plain file");
    assert!(matches!(
        promote_verified_model(&staging, &file, root.path()),
        Err(VoiceError::IncompleteInstallation)
    ));
}

#[test]
fn an_unreadable_model_directory_is_an_error_and_loses_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    write_model(&destination, &MODEL_FILES[..2], b"old");
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o300))
        .expect("make the directory unreadable");
    let result = promote_verified_model(&staging, &destination, root.path());
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))
        .expect("restore permissions");
    assert!(matches!(result, Err(VoiceError::Io(_))), "{result:?}");
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("old file"),
        b"old"
    );
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[1])).expect("old file"),
        b"old"
    );
    assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 2);
    assert!(
        staging.exists(),
        "the verified copy is not consumed on failure"
    );
}

#[test]
fn a_directory_that_turns_unreadable_after_the_move_is_put_back_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    write_model(&destination, &MODEL_FILES[..2], b"old");
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o300))
        .expect("make the directory unreadable");
    // Straight into the aside-and-inspect step: the pre-checks would have refused earlier.
    let result = replace_incomplete_model(&staging, &destination, root.path());
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))
        .expect("restore permissions");
    assert!(matches!(result, Err(VoiceError::Io(_))), "{result:?}");
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("old file"),
        b"old"
    );
    assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 2);
    assert!(staging.exists());
}

#[test]
fn a_link_swapped_in_after_the_checks_is_never_followed_or_replaced() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    let elsewhere = root.path().join("elsewhere");
    write_model(&elsewhere, &MODEL_FILES[..2], b"external");
    std::os::unix::fs::symlink(&elsewhere, &destination).expect("create symlink");
    // Inspection never follows a link, so a link at the inspected path is foreign.
    assert_eq!(
        inspect_model(&destination).expect("inspect"),
        ModelState::Foreign
    );
    // Straight into the aside-and-inspect step, as if a link took the place of a plain
    // directory after the checks. Whatever stops it (the move onto our placeholder directory
    // is refused for a link), the link stays where it was and its target is untouched.
    assert!(replace_incomplete_model(&staging, &destination, root.path()).is_err());
    assert!(
        fs::symlink_metadata(&destination)
            .expect("restored")
            .file_type()
            .is_symlink(),
        "the link is back where it was"
    );
    assert_eq!(
        fs::read(elsewhere.join(MODEL_FILES[0])).expect("external"),
        b"external"
    );
    assert_eq!(
        fs::read(elsewhere.join(MODEL_FILES[1])).expect("external"),
        b"external"
    );
    assert!(staging.exists());
    assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 3);
}

#[test]
fn a_failed_restore_keeps_the_data_and_names_where_it_is() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (aside, destination) = (root.path().join("aside"), root.path().join("model"));
    write_model(&aside, &MODEL_FILES[..1], b"mine");
    fs::write(aside.join("notes.txt"), b"keep").expect("write extra file");
    // Something new now occupies the place, so the folder cannot go back.
    write_model(&destination, &MODEL_FILES, b"theirs");
    match restore_aside(&aside, &destination) {
        Err(VoiceError::FolderKept(kept)) => assert_eq!(kept, aside),
        other => panic!("expected the kept location, got {other:?}"),
    }
    assert_eq!(
        fs::read(aside.join("notes.txt")).expect("kept file"),
        b"keep"
    );
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("theirs"),
        b"theirs"
    );
}

#[test]
fn a_competitor_that_completes_first_wins_and_only_the_verified_leftover_is_dropped() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (aside, destination) = (root.path().join("aside"), root.path().join("model"));
    let missing_staging = root.path().join("staging");
    write_model(&aside, &MODEL_FILES[..2], b"old");
    write_model(&destination, &MODEL_FILES, b"theirs");
    assert!(!settle_replacement(&missing_staging, &destination, &aside).expect("settle"));
    assert!(!aside.exists(), "the verified incomplete leftover is gone");
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[3])).expect("theirs"),
        b"theirs"
    );
}

#[test]
fn a_failed_promotion_puts_the_old_directory_back_or_says_where_it_is() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (aside, destination) = (root.path().join("aside"), root.path().join("model"));
    let missing_staging = root.path().join("staging");
    write_model(&aside, &MODEL_FILES[..2], b"old");
    // No competitor and no verified copy: the old directory returns and the failure is reported.
    assert!(matches!(
        settle_replacement(&missing_staging, &destination, &aside),
        Err(VoiceError::Io(_))
    ));
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("restored"),
        b"old"
    );
    assert!(!aside.exists());

    // The place is taken by something that is not a complete model: nothing is deleted and
    // the kept location is reported instead of a plain error.
    let aside = root.path().join("aside2");
    write_model(&aside, &MODEL_FILES[..2], b"old");
    fs::write(destination.join("theirs.txt"), b"x").expect("occupy the place");
    let result = settle_replacement(&missing_staging, &destination, &aside);
    assert!(
        matches!(result, Err(VoiceError::FolderKept(_))),
        "{result:?}"
    );
    assert_eq!(fs::read(aside.join(MODEL_FILES[0])).expect("kept"), b"old");
}

#[test]
fn model_named_files_without_hulls_notice_are_never_replaced() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    // Same names as Hull's files, but nothing shows Hull wrote them: the person's own.
    write_model(&destination, &MODEL_FILES[..1], b"mine");
    assert_eq!(
        inspect_model(&destination).expect("inspect"),
        ModelState::Foreign
    );
    fs::write(destination.join("NOTICE.txt"), b"someone else's notice").expect("write notice");
    assert_eq!(
        inspect_model(&destination).expect("inspect"),
        ModelState::Foreign
    );
    assert!(matches!(
        promote_verified_model(&staging, &destination, root.path()),
        Err(VoiceError::IncompleteInstallation)
    ));
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[0])).expect("kept"),
        b"mine"
    );
}

#[test]
fn a_directory_that_looks_incomplete_only_by_name_is_not_replaced() {
    let root = tempfile::tempdir().expect("temporary directory");
    let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
    write_model(&staging, &MODEL_FILES, b"new");
    write_model(&destination, &MODEL_FILES[1..], b"old");
    fs::create_dir(destination.join(MODEL_FILES[0])).expect("directory with a model name");
    assert_eq!(
        inspect_model(&destination).expect("inspect"),
        ModelState::Foreign
    );
    assert!(matches!(
        promote_verified_model(&staging, &destination, root.path()),
        Err(VoiceError::IncompleteInstallation)
    ));
    assert!(destination.join(MODEL_FILES[0]).is_dir());
    assert_eq!(
        fs::read(destination.join(MODEL_FILES[1])).expect("old file"),
        b"old"
    );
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

    let result = extract_to_staging(
        archive_path,
        staging,
        cancellation,
        MODEL_ARCHIVE_SHA256,
        MODEL_DOWNLOAD_BYTES,
    )
    .await;

    assert!(matches!(result, Err(VoiceError::Cancelled)));
    assert!(!staging_path.exists());
}
