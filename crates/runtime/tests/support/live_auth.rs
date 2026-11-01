use std::{fs, io, path::Path};

/// Copies saved provider metadata into disposable test data and shares its OAuth refresh locks.
///
/// OAuth credentials remain in the current user's Keychain. A live test may refresh and rotate
/// the referenced credential, so the disposable Runtime must serialize with other Hull processes
/// using the same saved data directory's lock root. The metadata copy is restricted to the current
/// user on Unix.
pub fn copy_saved_oauth_metadata(source: &Path, destination: &Path) -> io::Result<()> {
    if !source.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "saved OAuth data directory must be absolute",
        ));
    }
    for name in ["provider-routes.json", "provider-auth.json"] {
        fs::copy(source.join(name), destination.join(name))?;
    }
    restrict_auth_metadata(destination)?;
    share_oauth_refresh_locks(source, destination)?;
    Ok(())
}

#[cfg(unix)]
fn share_oauth_refresh_locks(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::unix::fs::symlink;

    let lock_root = source.join("oauth-refresh-locks");
    fs::create_dir_all(&lock_root)?;
    symlink(lock_root, destination.join("oauth-refresh-locks"))
}

#[cfg(not(unix))]
fn share_oauth_refresh_locks(_source: &Path, _destination: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "live OAuth acceptance requires shared Unix refresh locks",
    ))
}

#[cfg(unix)]
fn restrict_auth_metadata(destination: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(
        destination.join("provider-auth.json"),
        fs::Permissions::from_mode(0o600),
    )
}

#[cfg(not(unix))]
fn restrict_auth_metadata(_destination: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    
    


}
