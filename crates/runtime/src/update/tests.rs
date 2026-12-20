use super::*;

fn release(tag: &str, prerelease: bool) -> Release {
    let asset = |name: String| ReleaseAsset {
        browser_download_url: format!("{DOWNLOAD_PREFIX}{tag}/{name}"),
        name,
    };
    Release {
        tag_name: tag.to_owned(),
        draft: false,
        prerelease,
        body: None,
        assets: vec![
            asset(format!("Hull-{tag}-macos-arm64.zip")),
            asset("SHA256SUMS.txt".to_owned()),
        ],
    }
}

fn selected(current: &str, releases: Vec<Release>) -> Option<String> {
    select_update(current, releases)
        .unwrap()
        .map(|update| update.version)
}

#[test]
fn alpha_build_gets_the_highest_newer_alpha() {
    let releases = vec![
        release("v0.1.0-alpha.5", true),
        release("v0.1.0-alpha.10", true),
        release("v0.1.0-alpha.6", true),
    ];
    assert_eq!(
        selected("v0.1.0-alpha.5", releases),
        Some("v0.1.0-alpha.10".to_owned())
    );
}

#[test]
fn alpha_can_install_beta_without_a_reset_warning() {
    let mut beta = release("v0.1.0-beta.1", true);
    beta.body = Some("> [!NOTE]\n> Hull upgrades your existing data and keeps a copy.".into());
    let update = select_update("v0.1.0-alpha.61", vec![beta])
        .unwrap()
        .unwrap();
    assert_eq!(update.version, "v0.1.0-beta.1");
    assert!(!update.resets_data);
}

fn notes_versions(current: &str, releases: Vec<Release>) -> Vec<String> {
    select_update(current, releases)
        .unwrap()
        .unwrap()
        .notes
        .into_iter()
        .map(|entry| entry.version)
        .collect()
}

#[test]
fn update_lists_notes_for_every_skipped_version_newest_first() {
    let releases = (9..=16)
        .map(|n| release(&format!("v0.1.0-alpha.{n}"), true))
        .collect();
    assert_eq!(
        notes_versions("v0.1.0-alpha.13", releases),
        ["v0.1.0-alpha.16", "v0.1.0-alpha.15", "v0.1.0-alpha.14"]
    );
    let single = vec![
        release("v0.1.0-alpha.5", true),
        release("v0.1.0-alpha.6", true),
    ];
    assert_eq!(notes_versions("v0.1.0-alpha.5", single), ["v0.1.0-alpha.6"]);
}

#[test]
fn update_spanning_more_than_ten_releases_keeps_all_notes_and_orders_alpha_10_after_9() {
    let releases: Vec<Release> = (1..=14)
        .map(|n| release(&format!("v0.1.0-alpha.{n}"), true))
        .collect();
    let versions = notes_versions("v0.1.0-alpha.1", releases);
    assert_eq!(versions.len(), 13);
    assert_eq!(versions[0], "v0.1.0-alpha.14");
    assert_eq!(versions[4], "v0.1.0-alpha.10");
    assert_eq!(versions[5], "v0.1.0-alpha.9");
    assert_eq!(
        selected("v0.1.0-alpha.9", vec![release("v0.1.0-alpha.10", true)]),
        Some("v0.1.0-alpha.10".to_owned())
    );
}

#[test]
fn a_reset_in_a_skipped_release_warns_even_when_the_newest_has_none() {
    let mut skipped = release("v0.1.0-alpha.7", true);
    skipped.body = Some("> [!IMPORTANT]\n> Hull starts with a fresh database.".to_owned());
    let releases = vec![
        release("v0.1.0-alpha.8", true),
        skipped,
        release("v0.1.0-alpha.6", true),
    ];
    let update = select_update("v0.1.0-alpha.6", releases).unwrap().unwrap();
    assert!(update.resets_data);
    assert_eq!(update.version, "v0.1.0-alpha.8");
}

#[test]
fn stable_build_ignores_prereleases_and_alpha_build_sees_the_stable_release() {
    let alpha = || vec![release("v0.2.0-alpha.1", true)];
    assert_eq!(selected("v0.1.0", alpha()), None);
    let both = || vec![release("v0.1.0", false), release("v0.1.0-alpha.9", true)];
    assert_eq!(
        selected("v0.1.0-alpha.5", both()),
        Some("v0.1.0".to_owned())
    );
}

#[test]
fn equal_older_draft_and_incomplete_releases_are_not_updates() {
    let mut draft = release("v0.1.0-alpha.9", true);
    draft.draft = true;
    let mut missing_checksums = release("v0.1.0-alpha.8", true);
    missing_checksums.assets.pop();
    let releases = vec![
        release("v0.1.0-alpha.5", true),
        release("v0.1.0-alpha.4", true),
        draft,
        missing_checksums,
    ];
    assert_eq!(selected("v0.1.0-alpha.5", releases), None);
}

#[test]
fn a_current_version_that_is_not_a_tag_is_an_error() {
    assert!(matches!(
        select_update("dev", Vec::new()),
        Err(UpdateError::InvalidVersion { .. })
    ));
}

#[test]
fn only_an_explicit_database_reset_warning_is_a_reset() {
    let reset = "intro\n\n> [!IMPORTANT]\n> This release changes how Hull stores data.\n\n- change";
    assert!(!notes_reset_data(reset));
    assert!(notes_reset_data(
        "> [!IMPORTANT]\n> This release starts with a fresh database."
    ));
    assert!(!notes_reset_data("> [!NOTE]\n> Stores data differently."));
    assert!(!notes_reset_data(
        "> [!IMPORTANT]\n> Needs macOS 26.\n\nSaves your data nowhere."
    ));
}

#[test]
fn checksum_lines_match_the_exact_asset_name() {
    let hash = "a".repeat(64);
    let sums = format!(
        "{hash}  Hull-v1-macos-arm64.zip\n{}  other.zip\n",
        "b".repeat(64)
    );
    assert_eq!(checksum_for(&sums, "Hull-v1-macos-arm64.zip"), Some(hash));
    assert_eq!(checksum_for(&sums, "Hull-v1"), None);
}

#[test]
fn signing_identity_needs_identifier_and_team() {
    let signed = "Executable=/x\nIdentifier=com.hull.desktop.app\nTeamIdentifier=ABCDE12345\n";
    assert_eq!(
        parse_signing_identity(signed),
        Some(SigningIdentity {
            identifier: "com.hull.desktop.app".to_owned(),
            team: "ABCDE12345".to_owned()
        })
    );
    assert_eq!(
        parse_signing_identity("Identifier=a\nTeamIdentifier=not set\n"),
        None
    );
}

#[tokio::test]
async fn checksum_mismatch_stops_before_unpacking() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("Hull.zip");
    std::fs::write(&archive, b"tampered").unwrap();
    let result = verify_archive(
        dir.path(),
        &archive,
        &"0".repeat(64),
        &"1".repeat(64),
        dir.path(),
    )
    .await;
    assert!(matches!(result, Err(UpdateError::ChecksumMismatch)));
    assert!(!dir.path().join("unpacked").exists());
}

#[tokio::test]
async fn unsigned_update_with_a_matching_checksum_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("src/Hull.app/Contents");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("Info.plist"), b"x").unwrap();
    let archive = dir.path().join("Hull.zip");
    let status = std::process::Command::new("/usr/bin/ditto")
        .args(["-c", "-k", "--keepParent"])
        .arg(dir.path().join("src/Hull.app"))
        .arg(&archive)
        .status()
        .unwrap();
    assert!(status.success());
    let hash: String = Sha256::digest(std::fs::read(&archive).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let result = verify_archive(dir.path(), &archive, &hash, &hash, dir.path()).await;
    assert!(matches!(result, Err(UpdateError::SignatureInvalid(_))));
}

#[test]
fn swap_exchanges_the_bundle_with_the_verified_update() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Hull.app");
    let new_bundle = dir.path().join("new/Hull.app");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::create_dir_all(&new_bundle).unwrap();
    std::fs::write(bundle.join("version"), "old").unwrap();
    std::fs::write(new_bundle.join("version"), "new").unwrap();
    swap_bundle(&bundle, &new_bundle).unwrap();
    assert_eq!(
        std::fs::read_to_string(bundle.join("version")).unwrap(),
        "new"
    );
    assert_eq!(
        std::fs::read_to_string(new_bundle.join("version")).unwrap(),
        "old"
    );
}

#[test]
fn failed_swap_leaves_the_original_bundle_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Hull.app");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("version"), "old").unwrap();
    let result = swap_bundle(&bundle, &dir.path().join("missing/Hull.app"));
    assert!(matches!(result, Err(UpdateError::Io { .. })));
    assert_eq!(
        std::fs::read_to_string(bundle.join("version")).unwrap(),
        "old"
    );
}

#[test]
fn an_app_translocated_by_macos_cannot_update_itself() {
    let translocated = Path::new(
        "/private/var/folders/x/T/AppTranslocation/ID/d/Hull.app/Contents/MacOS/hull-app",
    );
    assert!(matches!(
        bundle_of(translocated),
        Err(UpdateError::Translocated)
    ));
    let installed = Path::new("/Applications/Hull.app/Contents/MacOS/hull-app");
    assert_eq!(
        bundle_of(installed).unwrap(),
        Path::new("/Applications/Hull.app")
    );
}
