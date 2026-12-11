//! Helper used by the local Windows updater restart fixture.

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use hull_runtime::{
        WebSearchProvider, save_web_search_key,
        update::windows_transaction::{SupervisorScenario, Transaction, health::MAX_RECEIPT_BYTES},
        web_search_key_saved,
    };
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };
    use std::{
        fs,
        io::{Read, Write},
        path::PathBuf,
    };

    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("missing fixture root")?);
    let first = args.next().ok_or("missing fixture action")?;
    let (action, locations) = if first == "--profile" {
        let profile = PathBuf::from(args.next().ok_or("missing fixture profile")?);
        if args.next().as_deref() != Some(std::ffi::OsStr::new("--working-directory")) {
            return Err("expected fixture working directory".into());
        }
        let working_dir = PathBuf::from(args.next().ok_or("missing fixture working directory")?);
        (
            args.next().ok_or("missing fixture action")?,
            Some((profile, working_dir)),
        )
    } else {
        (first, None)
    };
    let parameters = args.collect::<Vec<_>>();
    let expected_count = match action.to_str() {
        Some("stage") => 1,
        Some("stage-handoff") => 2,
        Some("handoff") => 4,
        Some("confirm-started" | "authorize-activation") => 3,
        Some("supervise") if locations.is_some() && parameters.len() == 2 => 2,
        Some("supervise") => 4,
        Some("restart-confirmed") if locations.is_some() && parameters.len() == 1 => 1,
        Some("restart-confirmed") => 3,
        _ => 0,
    };
    if parameters.len() != expected_count
        || fs::read(root.join(".hull-update-fixture"))? != b"Hull isolated update fixture"
    {
        return Err("expected an isolated update fixture".into());
    }
    let transaction = match locations {
        Some((profile, working_dir)) => {
            Transaction::open_for_profile(&root, &profile, &working_dir)?
        }
        None => Transaction::open(&root)?,
    };
    match action.to_str() {
        Some("keygen") => {
            let document = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .map_err(|_| "could not generate disposable fixture signer")?;
            let key = Ed25519KeyPair::from_pkcs8(document.as_ref())
                .map_err(|_| "invalid fixture signer")?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(root.join("fixture-signer.pk8"))?
                .write_all(document.as_ref())?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(root.join("fixture-publisher.pub"))?
                .write_all(key.public_key().as_ref())?;
        }
        Some("sign") => {
            let key = Ed25519KeyPair::from_pkcs8(&fs::read(root.join("fixture-signer.pk8"))?)
                .map_err(|_| "invalid fixture signer")?;
            let manifest = fs::read(root.join("windows-release.json"))?;
            fs::write(
                root.join("windows-release.sig"),
                key.sign(&manifest).as_ref(),
            )?;
        }
        Some("stage") => {
            let key: [u8; 32] = fs::read(root.join("fixture-publisher.pub"))?
                .try_into()
                .map_err(|_| "invalid fixture publisher pin")?;
            let tag = parameters[0]
                .to_str()
                .ok_or("invalid expected release tag")?;
            transaction.stage_signed_release(tag, &key)?;
        }
        Some("stage-handoff") => {
            let tag = parameters[0]
                .to_str()
                .ok_or("invalid expected release tag")?;
            let hash = hull_core::ContentHash::new(parameters[1].to_string_lossy().as_ref())?;
            transaction.stage_fixture_handoff(tag, &hash)?;
        }
        Some("handoff") => {
            make_fixture_stdio_private()?;
            let hash = hull_core::ContentHash::new(parameters[0].to_string_lossy().as_ref())?;
            let pid = parameters[1]
                .to_str()
                .ok_or("invalid original process id")?
                .parse()?;
            let result = transaction.accept_verified_handoff(pid, &hash, &parameters[2..])?;
            eprintln!("Windows fixture handoff outcome: {result:?}");
        }
        Some("begin") => transaction.begin()?,
        Some("begin-store") => transaction.begin_with_store()?,
        Some("retire") => transaction.retire_installed()?,
        Some("activate") => transaction.activate_staged()?,
        Some("confirm-started" | "authorize-activation") => {
            let nonce = parameters[0].to_str().ok_or("invalid startup challenge")?;
            let pid = parameters[1]
                .to_str()
                .ok_or("invalid startup process")?
                .parse()?;
            let hash = hull_core::ContentHash::new(parameters[2].to_string_lossy().as_ref())?;
            let mut receipt = Vec::new();
            std::io::stdin()
                .take(MAX_RECEIPT_BYTES as u64 + 1)
                .read_to_end(&mut receipt)?;
            if action == "authorize-activation" {
                let frame = transaction.authorize_activation(&receipt, nonce, pid, &hash)?;
                std::io::stdout().write_all(&frame)?;
            } else {
                transaction.confirm_started(&receipt, nonce, pid, &hash)?;
            }
        }
        Some("archive-confirmed") => {
            if let Some(archived) = transaction.archive_confirmed()? {
                println!("{}", archived.display());
            }
        }
        Some("recover") => println!("{:?}", transaction.recover()?),
        Some("supervise" | "restart-confirmed") => {
            make_fixture_stdio_private()?;
            let hash = hull_core::ContentHash::new(parameters[0].to_string_lossy().as_ref())?;
            let outcome = if action == "restart-confirmed" {
                transaction.restart_confirmed(&hash, &parameters[1..])?
            } else {
                let scenario = match parameters[1].to_str() {
                    Some("normal") => SupervisorScenario::Normal,
                    Some("early-exit") => SupervisorScenario::EarlyExit,
                    Some("timeout") => SupervisorScenario::Timeout,
                    Some("hold-at-launch") => SupervisorScenario::HoldAtLaunch,
                    Some("hold-before") => SupervisorScenario::HoldBeforeConfirmation,
                    Some("hold-after") => SupervisorScenario::HoldAfterConfirmation,
                    Some("fail-activation") => SupervisorScenario::FailActivation,
                    _ => return Err("unknown supervisor fixture scenario".into()),
                };
                transaction.supervise_restart(&hash, scenario, &parameters[2..])?
            };
            println!("{outcome:?}");
        }
        Some("seed-key") => save_web_search_key(
            &root.join("data"),
            WebSearchProvider::Firecrawl,
            Some("hull-update-synthetic-search-key"),
        )?,
        Some("key-saved") => println!(
            "{}",
            web_search_key_saved(&root.join("data"), WebSearchProvider::Firecrawl,)?
        ),
        _ => return Err("unknown fixture action".into()),
    }
    Ok(())
}

#[cfg(windows)]
fn make_fixture_stdio_private() -> std::io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation},
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };
    for standard in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: The standard handle is borrowed from this disposable supervisor process.
        let handle = unsafe { GetStdHandle(standard) };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            // SAFETY: The borrowed standard handle remains open while changing its inherit flag.
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The update fixture requires Windows.");
    std::process::exit(1);
}
