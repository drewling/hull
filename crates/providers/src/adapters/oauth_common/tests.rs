use super::namespaced_service;
use std::ffi::OsString;

#[test]
fn missing_keychain_suffix_keeps_the_default_service() {
    assert_eq!(
        namespaced_service("hull.provider", None).unwrap(),
        "hull.provider"
    );
}

#[test]
fn empty_keychain_suffix_is_rejected() {
    assert!(namespaced_service("hull.provider", Some(OsString::new())).is_err());
    assert!(namespaced_service("hull.provider", Some(" \t ".into())).is_err());
}

#[cfg(unix)]
#[test]
fn non_utf8_keychain_suffix_is_rejected() {
    use std::os::unix::ffi::OsStringExt;

    assert!(namespaced_service("hull.provider", Some(OsString::from_vec(vec![0xff]))).is_err());
}
