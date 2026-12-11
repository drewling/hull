use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

pub(crate) fn shell_command(
    command: &str,
    environment: &[(OsString, OsString)],
) -> Option<(PathBuf, Vec<String>)> {
    let (_, system_root) = environment
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(OsStr::new("SystemRoot")))?;
    let system_root = PathBuf::from(system_root);
    if !system_root.is_absolute() {
        return None;
    }
    let executable = system_root.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    // Redirected PowerShell progress records otherwise pollute command stderr with CLIXML.
    let script = format!(
        "[Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)\n[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$ProgressPreference = 'SilentlyContinue'\n{command}"
    );
    let utf16le = script
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let arguments = vec![
        "-NoLogo".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-EncodedCommand".into(),
        STANDARD.encode(utf16le),
    ];
    Some((executable, arguments))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_unicode_and_nested_quotes_through_native_powershell() {
        let root = std::env::var_os("SystemRoot").unwrap();
        let environment = [("sYSTEMrOOT".into(), root)];
        let command = r#"Start-Sleep -Milliseconds 5; [Console]::WriteLine('résumé & ''quoted'''); [Console]::Error.WriteLine('fixture stderr'); exit 7"#;
        let (executable, arguments) = shell_command(command, &environment).unwrap();
        let output = std::process::Command::new(executable)
            .args(arguments)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "résumé & 'quoted'"
        );
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            "fixture stderr"
        );
    }
}
