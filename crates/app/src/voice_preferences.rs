use std::{fs, path::PathBuf};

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

fn preferences_path() -> PathBuf {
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
    let path = preferences_path();
    let parent = path
        .parent()
        .ok_or_else(|| "Preferences path has no parent directory".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut content = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|error| format!("Could not read preferences: {error}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(error) => return Err(format!("Could not read preferences: {error}")),
    };
    let Some(preferences) = content.as_object_mut() else {
        return Err("Preferences file must contain a JSON object".to_owned());
    };
    preferences.insert("hold_to_talk".to_owned(), serde_json::Value::Bool(enabled));
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_vec_pretty(&content).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    fs::rename(&temporary, &path).map_err(|error| error.to_string())
}
