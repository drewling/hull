//! External Windows updater. The executable stays beside, never inside, the slot being replaced.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
use std::{ffi::OsStr, path::PathBuf};

#[cfg(windows)]
use hull_core::ContentHash;
#[cfg(windows)]
use hull_runtime::update::windows_transaction::Transaction;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    if arguments
        .first()
        .is_none_or(|argument| argument != "--handoff")
    {
        return hull_runtime::update::windows_transaction::launch_managed(&arguments)
            .map_err(Into::into);
    }
    let mut args = arguments.into_iter().skip(1);
    let root = PathBuf::from(args.next().ok_or("missing managed installation root")?);
    let profile = PathBuf::from(args.next().ok_or("missing Hull data profile")?);
    let working_dir = PathBuf::from(args.next().ok_or("missing original working directory")?);
    let hash = args.next().ok_or("missing candidate executable digest")?;
    let hash = ContentHash::new(hash.to_str().ok_or("invalid candidate digest")?)?;
    let pid = args
        .next()
        .ok_or("missing original process id")?
        .to_str()
        .ok_or("invalid original process id")?
        .parse::<u32>()?;
    let arguments = args.collect::<Vec<_>>();
    if !matches!(arguments.as_slice(), [] | [_, _])
        || (arguments.len() == 2 && arguments[0] != OsStr::new("--data-dir"))
    {
        return Err("unexpected desktop restart arguments".into());
    }

    let root = std::path::absolute(root)?;
    let executable = std::env::current_exe()?.canonicalize()?;
    if executable != root.join("hull-updater.exe").canonicalize()? {
        return Err("updater is not running from the managed installation".into());
    }
    let transaction = Transaction::open_for_profile(&root, &profile, &working_dir)?;
    let result = transaction.accept_verified_handoff(pid, &hash, &arguments)?;
    eprintln!("Hull updater outcome: {result:?}");
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The managed updater requires Windows.");
    std::process::exit(1);
}
