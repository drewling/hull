use std::{fs, io, path::Path};

/// Copies only the saved provider route and auth metadata into disposable test data.
///
/// The auth metadata copy is restricted to the current user on Unix.
pub fn copy_saved_oauth_metadata(source: &Path, destination: &Path) -> io::Result<()> {
    for name in ["provider-routes.json", "provider-auth.json"] {
        fs::copy(source.join(name), destination.join(name))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            destination.join("provider-auth.json"),
            fs::Permissions::from_mode(0o600),
        )?;
    }
    Ok(())
}
