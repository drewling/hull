use std::{fs, io::Read, path::Path};

use super::HostProviderConfigError;
use hull_providers::RouteFile;

pub(super) fn read_route_config(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let file = fs::File::open(path)?;
    let mut contents = Vec::new();
    file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut contents)?;
    if contents.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "provider route configuration exceeds the size limit",
        ));
    }
    Ok(contents)
}

pub(super) fn read_routes(
    path: &Path,
) -> Result<Option<(RouteFile, Vec<u8>)>, HostProviderConfigError> {
    let contents = match read_route_config(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(HostProviderConfigError::Read(error)),
    };
    let mut file: RouteFile =
        serde_json::from_slice(&contents).map_err(HostProviderConfigError::InvalidJson)?;
    let configured_default = file.default_route.clone();
    if !file
        .routes
        .iter()
        .any(|route| route.id == configured_default)
    {
        // A removed selection is recoverable. Validate all route entries using a real route,
        // then preserve the stale selection so Runtime can replace it after sign-in.
        let Some(validation_default) = file.routes.first().map(|route| route.id.clone()) else {
            return Err(HostProviderConfigError::Invalid);
        };
        file.default_route = validation_default;
    }
    #[cfg(test)]
    file.prepare_loopback_fixture()
        .map_err(|_| HostProviderConfigError::Invalid)?;
    #[cfg(not(test))]
    file.prepare()
        .map_err(|_| HostProviderConfigError::Invalid)?;
    file.default_route = configured_default;
    Ok(Some((file, contents)))
}
