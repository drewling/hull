use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VoicePreferences {
    pub hold_to_talk: bool,
}

impl gpui::Global for VoicePreferences {}

impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            hold_to_talk: load_hold_to_talk(),
        }
    }
}

impl VoicePreferences {
    pub(crate) fn set_hold_to_talk(&mut self, enabled: bool) -> Result<(), String> {
        let previous = self.hold_to_talk;
        self.hold_to_talk = enabled;
        if let Err(error) = save_hold_to_talk(enabled) {
            self.hold_to_talk = previous;
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn preferences_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join("Library/Application Support/Hull/preferences.json");
    }
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Hull/preferences.json");
    }
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(config).join("hull/preferences.json");
    }
    std::env::var_os("HOME").map_or_else(
        || PathBuf::from("preferences.json"),
        |home| PathBuf::from(home).join(".config/hull/preferences.json"),
    )
}

fn load_hold_to_talk() -> bool {
    fs::read_to_string(preferences_path())
        .ok()
        .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
        .and_then(|value| {
            value
                .get("hold_to_talk")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(true)
}

fn save_hold_to_talk(enabled: bool) -> Result<(), String> {
    update_preferences(&preferences_path(), |preferences| {
        preferences.insert("hold_to_talk".to_owned(), serde_json::Value::Bool(enabled));
        Ok(())
    })
}

pub(crate) fn load_seat_composer_draft(
    path: &Path,
    data_dir: Option<&Path>,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
) -> Result<Option<String>, String> {
    let Some(data_dir) = data_dir else {
        return Ok(None);
    };
    let preferences = read_preferences(path)?;
    let preferences = preferences
        .as_object()
        .ok_or_else(|| "Preferences file must contain a JSON object".to_owned())?;
    let Some(drafts) = preferences.get("seat_composer_drafts") else {
        return Ok(None);
    };
    let drafts = drafts
        .as_object()
        .ok_or_else(|| "Seat composer drafts must contain a JSON object".to_owned())?;
    drafts
        .get(&seat_draft_key(data_dir, project, seat))
        .map(|draft| {
            draft
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "Seat composer draft must be a string".to_owned())
        })
        .transpose()
}

pub(crate) fn save_seat_composer_draft(
    path: &Path,
    data_dir: Option<&Path>,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
    text: &str,
) -> Result<(), String> {
    let Some(data_dir) = data_dir else {
        return Ok(());
    };
    update_preferences(path, |preferences| {
        if text.is_empty() {
            if let Some(drafts) = preferences.get_mut("seat_composer_drafts") {
                let drafts = drafts
                    .as_object_mut()
                    .ok_or_else(|| "Seat composer drafts must contain a JSON object".to_owned())?;
                drafts.remove(&seat_draft_key(data_dir, project, seat));
                if drafts.is_empty() {
                    preferences.remove("seat_composer_drafts");
                }
            }
        } else {
            let drafts = preferences
                .entry("seat_composer_drafts".to_owned())
                .or_insert_with(|| serde_json::json!({}));
            let drafts = drafts
                .as_object_mut()
                .ok_or_else(|| "Seat composer drafts must contain a JSON object".to_owned())?;
            drafts.insert(
                seat_draft_key(data_dir, project, seat),
                serde_json::Value::String(text.to_owned()),
            );
        }
        Ok(())
    })
}

fn seat_draft_key(
    data_dir: &Path,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
) -> String {
    match project {
        Some(project) => format!("{}/{project}/{seat}", data_dir.display()),
        None => format!("{}/hull/{seat}", data_dir.display()),
    }
}

pub(crate) fn update_preferences(
    path: &Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), String>,
) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Preferences path has no parent directory".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut content = read_preferences(path)?;
    let Some(preferences) = content.as_object_mut() else {
        return Err("Preferences file must contain a JSON object".to_owned());
    };
    update(preferences)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_vec_pretty(&content).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    fs::rename(&temporary, path).map_err(|error| error.to_string())
}

pub(crate) fn read_preferences(path: &Path) -> Result<serde_json::Value, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|error| format!("Could not read preferences: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(error) => Err(format!("Could not read preferences: {error}")),
    }
}
