use super::*;

#[test]
fn project_shell_environment_keeps_login_values_and_drops_secrets() {
    let environment = project_shell_environment([
        (
            OsString::from("PATH"),
            OsString::from("/custom/bin:/usr/bin"),
        ),
        (OsString::from("HOME"), OsString::from("/home/test")),
        (OsString::from("USER"), OsString::from("test")),
        (OsString::from("SHELL"), OsString::from("/bin/sh")),
        (OsString::from("LANG"), OsString::from("en_US.UTF-8")),
        (OsString::from("TERM"), OsString::from("xterm")),
        (OsString::from("TMPDIR"), OsString::from("/tmp")),
        (
            OsString::from("AWS_SECRET_ACCESS_KEY"),
            OsString::from("must-not-pass"),
        ),
        (
            OsString::from("OPENAI_API_KEY"),
            OsString::from("must-not-pass"),
        ),
        (
            OsString::from("UNRELATED_SETTING"),
            OsString::from("must-not-pass"),
        ),
    ]);
    let environment: HashMap<_, _> = environment.into_iter().collect();

    assert_eq!(environment.len(), 7);
    assert_eq!(
        environment.get(std::ffi::OsStr::new("HOME")),
        Some(&OsString::from("/home/test"))
    );
    assert_eq!(
        environment.get(std::ffi::OsStr::new("USER")),
        Some(&OsString::from("test"))
    );
    let path = environment.get(std::ffi::OsStr::new("PATH")).unwrap();
    let path_entries = std::env::split_paths(path).collect::<Vec<_>>();
    assert_eq!(path_entries[0], PathBuf::from("/custom/bin"));
    for standard in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        assert!(path_entries.contains(&PathBuf::from(standard)));
    }
    assert!(!environment.contains_key(std::ffi::OsStr::new("AWS_SECRET_ACCESS_KEY")));
    assert!(!environment.contains_key(std::ffi::OsStr::new("OPENAI_API_KEY")));
    assert!(!environment.contains_key(std::ffi::OsStr::new("UNRELATED_SETTING")));
}






