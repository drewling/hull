use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use super::{HostProviderConfigError, host_provider_routes_path, write_atomically};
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
    let file = parse_routes(&contents)?;
    Ok(Some((file, contents)))
}

fn parse_routes(contents: &[u8]) -> Result<RouteFile, HostProviderConfigError> {
    let mut file: RouteFile =
        serde_json::from_slice(contents).map_err(HostProviderConfigError::InvalidJson)?;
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
    Ok(file)
}

/// The one editor of `provider-routes.json`. It reads and validates the current file, lets the
/// caller change `document`, then validates the result and replaces the file atomically. Other
/// routes and settings are kept as they are, and a file that cannot be read is never written.
pub(crate) struct RouteEditor {
    path: PathBuf,
    original: Vec<u8>,
    pub(crate) file: RouteFile,
    pub(crate) document: serde_json::Value,
}

impl RouteEditor {
    pub(crate) fn open(data_dir: &Path) -> Result<Self, HostProviderConfigError> {
        let path = host_provider_routes_path(data_dir);
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(HostProviderConfigError::Invalid);
        }
        let (file, original) = read_routes(&path)?.ok_or(HostProviderConfigError::Invalid)?;
        let document =
            serde_json::from_slice(&original).map_err(HostProviderConfigError::InvalidJson)?;
        Ok(Self {
            path,
            original,
            file,
            document,
        })
    }

    pub(crate) fn routes_mut(
        &mut self,
    ) -> Result<&mut Vec<serde_json::Value>, HostProviderConfigError> {
        self.document
            .get_mut("routes")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or(HostProviderConfigError::Invalid)
    }

    /// Serializes `document` after checking that the file it makes is valid and within the limit.
    pub(crate) fn prepare(&self) -> Result<Vec<u8>, HostProviderConfigError> {
        let bytes = serde_json::to_vec_pretty(&self.document)
            .map_err(HostProviderConfigError::InvalidJson)?;
        if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
            return Err(HostProviderConfigError::Invalid);
        }
        parse_routes(&bytes)?;
        Ok(bytes)
    }

    /// Writes bytes from `prepare`. Recheck before replacement, but an independent writer can
    /// still race the rename. This is not a compare-and-swap; the user can retry after a
    /// detected change.
    pub(crate) fn write(&self, bytes: &[u8]) -> Result<(), HostProviderConfigError> {
        if read_route_config(&self.path).map_err(HostProviderConfigError::Read)? != self.original {
            return Err(HostProviderConfigError::Invalid);
        }
        write_atomically(&self.path, bytes).map_err(HostProviderConfigError::Read)
    }

    pub(crate) fn save(&self) -> Result<(), HostProviderConfigError> {
        self.write(&self.prepare()?)
    }
}
