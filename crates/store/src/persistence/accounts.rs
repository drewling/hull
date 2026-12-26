//! Older Hull saved one route per model in `provider-routes.json`, and seats named a route. This
//! reads that file for the migration step that moves seats to account plus model, and then
//! rewrites it to hold only accounts.

use super::{PersistenceError, StoreError};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

/// The schema version whose migration step reads the saved routes.
pub(super) const VERSION: i64 = 137;

/// The file as it should read after the migration.
pub(super) struct AccountsFile {
    path: PathBuf,
    document: Value,
}

/// Fills `temp.saved_routes` for the migration step from the routes file beside `database`, and
/// returns the accounts that replace them. A missing file leaves the table empty.
pub(super) fn load(
    connection: &Connection,
    database: &Path,
) -> Result<Option<AccountsFile>, StoreError> {
    connection.execute_batch(
        "CREATE TEMP TABLE saved_routes(id TEXT PRIMARY KEY, account TEXT NOT NULL, model TEXT NOT NULL, effort TEXT)",
    )?;
    let path = database.with_file_name("provider-routes.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // Guessing here would lose which model each seat runs, so the file has to be readable.
    let mut document: Value = serde_json::from_slice(&bytes)
        .map_err(|_| StoreError::Persistence(PersistenceError::ProviderSettingsInvalid))?;
    let Some(mut routes) = document.get("routes").and_then(Value::as_array).cloned() else {
        return Ok(None);
    };
    // The old default route led the list, and a seat with no saved model started on the first
    // route that was turned on.
    let default = document["default_route"].as_str().map(str::to_owned);
    if let Some(index) = default.and_then(|id| routes.iter().position(|route| route["id"] == *id)) {
        routes[..=index].rotate_right(1);
    }
    let account = |route: &Value| {
        let id = route["credential_route"].as_str().or(route["id"].as_str());
        id.map(str::to_owned)
    };
    for route in &routes {
        let (Some(id), Some(account), Some(model)) = (
            route["id"].as_str(),
            account(route),
            route["model"].as_str(),
        ) else {
            // A rewrite must never turn a malformed saved route into a missing account.
            return Err(StoreError::Persistence(
                PersistenceError::ProviderSettingsInvalid,
            ));
        };
        connection.execute(
            "INSERT OR IGNORE INTO temp.saved_routes VALUES(?1,?2,?3,?4)",
            params![id, account, model, route["effort"].as_str()],
        )?;
    }
    let mut starting = routes.clone();
    starting.sort_by_key(|route| route["enabled"] == false);
    let mut accounts: Vec<Value> = Vec::new();
    for start in &starting {
        let Some(id) = account(start) else { continue };
        if accounts.iter().any(|saved| saved["id"] == *id) {
            continue;
        }
        let Some(mut saved) = routes.iter().find(|route| route["id"] == *id).cloned() else {
            continue;
        };
        let fields = saved.as_object_mut().ok_or(StoreError::Persistence(
            PersistenceError::ProviderSettingsInvalid,
        ))?;
        fields.remove("enabled");
        fields.remove("effort");
        for name in ["model", "effort"] {
            if let Some(value) = start.get(name) {
                fields.insert(name.to_owned(), value.clone());
            }
        }
        accounts.push(saved);
    }
    if let Some(fields) = document.as_object_mut() {
        fields.remove("default_route");
        fields.insert("routes".to_owned(), accounts.into());
    }
    Ok(Some(AccountsFile { path, document }))
}

impl AccountsFile {
    fn pending_path(&self) -> PathBuf {
        self.path.with_extension(format!("json.v{VERSION}.pending"))
    }

    /// Makes a retry survive a crash after the database has committed but before its matching
    /// routes rewrite.
    pub(super) fn mark_pending(&self) -> Result<(), StoreError> {
        let pending = self.pending_path();
        if pending.exists() {
            return Ok(());
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(pending)?;
        file.sync_all()?;
        Ok(())
    }

    /// Replaces the file atomically, keeping a copy of the old one.
    pub(super) fn save(&self) -> Result<(), StoreError> {
        let metadata = std::fs::symlink_metadata(&self.path)?;
        if !metadata.is_file() || metadata.permissions().readonly() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "provider routes must be a writable regular file",
            )
            .into());
        }
        let mut backup = self.path.clone().into_os_string();
        backup.push(format!(".pre-v{VERSION}.bak"));
        // The first copy holds the route-to-model map, so a second upgrade must not replace it.
        if !Path::new(&backup).exists() {
            std::fs::copy(&self.path, backup)?;
        }
        let directory = self.path.parent().unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&serde_json::to_vec_pretty(&self.document)?)?;
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|error| error.error)?;
        std::fs::remove_file(self.pending_path())?;
        Ok(())
    }
}

/// Retries the routes half of an interrupted account migration. The temporary route lookup is
/// only needed by the SQLite migration, so remove it before returning to normal Store use.
pub(super) fn retry_pending(connection: &Connection, database: &Path) -> Result<(), StoreError> {
    let pending = database.with_file_name(format!("provider-routes.json.v{VERSION}.pending"));
    if !pending.exists() {
        return Ok(());
    }
    let accounts = load(connection, database)?;
    connection.execute_batch("DROP TABLE IF EXISTS temp.saved_routes")?;
    if let Some(accounts) = accounts {
        accounts.save()?;
    } else {
        std::fs::remove_file(pending)?;
    }
    Ok(())
}
