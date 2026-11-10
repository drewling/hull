use std::process::Command;

pub(crate) fn reveal_file_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}
