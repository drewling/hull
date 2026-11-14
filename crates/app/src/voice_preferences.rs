use fs4::{FileExt, TryLockError};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoicePreferences {
    pub hold_to_talk: bool,
    pub limit_file_tools_to_project: bool,
    path: PathBuf,
}

impl gpui::Global for VoicePreferences {}

impl VoicePreferences {
    pub(crate) fn load(data_dir: Option<&Path>) -> Self {
        let path = preferences_path(data_dir);
        let hold_to_talk = load_hold_to_talk(&path);
        let file_tool_preference = hull_runtime::load_file_tool_limit_preference(&path);
        Self {
            hold_to_talk,
            limit_file_tools_to_project: file_tool_preference.is_enabled(),
            path,
        }
    }

    pub(crate) fn set_hold_to_talk(&mut self, enabled: bool) -> Result<(), String> {
        let previous = self.hold_to_talk;
        self.hold_to_talk = enabled;
        if let Err(error) = save_hold_to_talk(&self.path, enabled) {
            self.hold_to_talk = previous;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn set_limit_file_tools_to_project(&mut self, enabled: bool) -> Result<(), String> {
        let previous = self.limit_file_tools_to_project;
        self.limit_file_tools_to_project = enabled;
        if let Err(error) = save_limit_file_tools_to_project(&self.path, enabled) {
            self.limit_file_tools_to_project = previous;
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn preferences_path(data_dir: Option<&Path>) -> PathBuf {
    if let Some(data_dir) = data_dir {
        return data_dir.join("preferences.json");
    }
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

fn load_hold_to_talk(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
        .and_then(|value| {
            value
                .get("hold_to_talk")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(true)
}

fn save_hold_to_talk(path: &Path, enabled: bool) -> Result<(), String> {
    save_boolean_preference(path, "hold_to_talk", enabled)
}

fn save_limit_file_tools_to_project(path: &Path, enabled: bool) -> Result<(), String> {
    save_boolean_preference(path, "limit_file_tools_to_project", enabled)
}

fn save_boolean_preference(path: &Path, key: &str, enabled: bool) -> Result<(), String> {
    update_preferences(path, |preferences| {
        preferences.insert(key.to_owned(), serde_json::Value::Bool(enabled));
        Ok(())
    })
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct SeatComposerDraft {
    pub text: String,
    pub schedule: bool,
}

pub(crate) fn load_seat_composer_draft(
    path: &Path,
    data_dir: Option<&Path>,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
) -> Result<Option<SeatComposerDraft>, String> {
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
    let key = seat_draft_key(data_dir, project, seat);
    let schedule = preferences
        .get("seat_schedule_drafts")
        .map(|value| {
            value
                .as_object()
                .ok_or_else(|| "Seat schedule drafts must contain a JSON object".to_owned())
                .and_then(|schedules| {
                    schedules.get(&key).map_or(Ok(false), |value| {
                        value
                            .as_bool()
                            .ok_or_else(|| "Seat schedule intent must be a boolean".to_owned())
                    })
                })
        })
        .transpose()?
        .unwrap_or(false);
    drafts
        .get(&key)
        .map(|draft| {
            let text = draft
                .as_str()
                .ok_or_else(|| "Seat composer draft must be a string".to_owned())?;
            Ok(SeatComposerDraft {
                text: text.to_owned(),
                schedule,
            })
        })
        .transpose()
}

pub(crate) fn save_seat_composer_draft(
    path: &Path,
    data_dir: Option<&Path>,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
    draft: &SeatComposerDraft,
) -> Result<(), String> {
    let Some(data_dir) = data_dir else {
        return Ok(());
    };
    update_preferences(path, |preferences| {
        let key = seat_draft_key(data_dir, project, seat);
        if draft.text.is_empty() {
            if let Some(drafts) = preferences.get_mut("seat_composer_drafts") {
                let drafts = drafts
                    .as_object_mut()
                    .ok_or_else(|| "Seat composer drafts must contain a JSON object".to_owned())?;
                drafts.remove(&key);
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
            drafts.insert(key.clone(), serde_json::Value::String(draft.text.clone()));
        }
        if draft.schedule && !draft.text.is_empty() {
            let schedules = preferences
                .entry("seat_schedule_drafts".to_owned())
                .or_insert_with(|| serde_json::json!({}));
            schedules
                .as_object_mut()
                .ok_or_else(|| "Seat schedule drafts must contain a JSON object".to_owned())?
                .insert(key, serde_json::Value::Bool(true));
        } else if let Some(schedules) = preferences.get_mut("seat_schedule_drafts") {
            let schedules = schedules
                .as_object_mut()
                .ok_or_else(|| "Seat schedule drafts must contain a JSON object".to_owned())?;
            schedules.remove(&key);
            if schedules.is_empty() {
                preferences.remove("seat_schedule_drafts");
            }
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

fn update_preferences(
    path: &Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), String>,
) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Preferences path has no parent directory".to_owned())?;
    fs::create_dir_all(parent).map_err(|_| "Could not create preferences directory".to_owned())?;
    // why: atomic replacement changes the preferences inode, so writers need a stable sidecar lock.
    let mut lock_name = path.as_os_str().to_os_string();
    lock_name.push(".lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(PathBuf::from(lock_name))
        .map_err(|_| "Could not lock preferences".to_owned())?;
    FileExt::try_lock(&lock_file).map_err(|error| match error {
        TryLockError::WouldBlock => {
            "Preferences are being updated by another Hull instance".to_owned()
        }
        TryLockError::Error(_) => "Could not lock preferences".to_owned(),
    })?;
    let mut content = read_preferences(path)?;
    let Some(preferences) = content.as_object_mut() else {
        return Err("Preferences file must contain a JSON object".to_owned());
    };
    update(preferences)?;
    let bytes = serde_json::to_vec_pretty(&content).map_err(|error| error.to_string())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    temporary
        .write_all(&bytes)
        .map_err(|error| error.to_string())?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    Ok(())
}

fn read_preferences(path: &Path) -> Result<serde_json::Value, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|error| format!("Could not read preferences: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(error) => Err(format!("Could not read preferences: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, sync::mpsc, thread};

    #[test]
    fn malformed_file_tool_preference_fails_closed_on_restart() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("preferences.json"),
            br#"{"limit_file_tools_to_project": "yes"}"#,
        )
        .unwrap();

        let preferences = VoicePreferences::load(Some(root.path()));
        assert!(preferences.limit_file_tools_to_project);
        assert!(
            hull_runtime::load_file_tool_limit_preference(&root.path().join("preferences.json"))
                .needs_recovery()
        );
    }

    #[test]
    fn saving_a_valid_limit_repairs_a_wrong_type_preference() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        fs::write(&path, br#"{"limit_file_tools_to_project":"yes"}"#).unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));

        assert!(preferences.limit_file_tools_to_project);
        preferences.set_limit_file_tools_to_project(false).unwrap();
        assert!(!preferences.limit_file_tools_to_project);
        assert!(!hull_runtime::load_file_tool_limit_preference(&path).needs_recovery());
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["limit_file_tools_to_project"], false);
    }

    #[test]
    fn valid_preferences_without_the_limit_key_remain_off() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("preferences.json"),
            br#"{"hold_to_talk":false}"#,
        )
        .unwrap();

        let preferences = VoicePreferences::load(Some(root.path()));
        assert!(!preferences.limit_file_tools_to_project);
    }

    #[test]
    fn invalid_preference_save_preserves_bytes_and_fail_closed_state() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let invalid = b"{invalid saved preferences";
        fs::write(&path, invalid).unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));

        assert!(preferences.set_limit_file_tools_to_project(false).is_err());
        assert!(preferences.limit_file_tools_to_project);
        assert!(hull_runtime::load_file_tool_limit_preference(&path).needs_recovery());
        assert_eq!(fs::read(path).unwrap(), invalid);
    }

    #[test]
    fn concurrent_app_writer_reports_conflict_without_losing_limit_preference() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        fs::write(&path, br#"{"hold_to_talk":true}"#).unwrap();
        let (read_sender, read_receiver) = mpsc::channel();
        let (continue_sender, continue_receiver) = mpsc::channel();
        let update_path = path.clone();
        let first_writer = thread::spawn(move || {
            update_preferences(&update_path, |preferences| {
                read_sender.send(()).unwrap();
                continue_receiver.recv().unwrap();
                preferences.insert(
                    "limit_file_tools_to_project".to_owned(),
                    serde_json::Value::Bool(true),
                );
                Ok(())
            })
        });
        read_receiver.recv().unwrap();

        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "voice_preferences::tests::preference_writer_child_expects_conflict",
                "--nocapture",
            ])
            .current_dir(root.path())
            .output()
            .unwrap();
        continue_sender.send(()).unwrap();
        first_writer.join().unwrap().unwrap();
        assert!(
            child.status.success(),
            "the concurrent App writer must report a save conflict"
        );
        let child_stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child_stdout.contains("preference_writer_child_expects_conflict ... ok"),
            "expected the child test to run, got stdout: {child_stdout}"
        );
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["limit_file_tools_to_project"], true);
        assert_eq!(saved["hold_to_talk"], true);
    }

    #[test]
    fn preference_writer_child_expects_conflict() {
        let data_dir = std::env::current_dir().unwrap();
        if !data_dir.join("preferences.json.lock").is_file() {
            return;
        }
        let mut preferences = VoicePreferences::load(Some(&data_dir));
        let error = preferences.set_hold_to_talk(false).unwrap_err();
        assert_eq!(
            error,
            "Preferences are being updated by another Hull instance"
        );
        assert!(preferences.hold_to_talk);
    }

    #[test]
    fn preference_updates_preserve_existing_keys_and_unrelated_temp_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let old_temporary = root.path().join("preferences.json.tmp");
        fs::write(&path, br#"{"unrelated":"preserve"}"#).unwrap();
        fs::write(&old_temporary, b"do not replace").unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        assert!(!preferences.limit_file_tools_to_project);
        preferences.set_limit_file_tools_to_project(true).unwrap();
        assert!(preferences.limit_file_tools_to_project);
        preferences.set_limit_file_tools_to_project(false).unwrap();
        assert!(!preferences.limit_file_tools_to_project);
        preferences.set_limit_file_tools_to_project(true).unwrap();
        preferences.set_hold_to_talk(false).unwrap();
        preferences.set_hold_to_talk(true).unwrap();
        preferences.set_hold_to_talk(false).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["unrelated"], "preserve");
        assert_eq!(saved["hold_to_talk"], false);
        assert_eq!(saved["limit_file_tools_to_project"], true);
        assert_eq!(fs::read(old_temporary).unwrap(), b"do not replace");
        let reopened = VoicePreferences::load(Some(root.path()));
        assert!(!reopened.hold_to_talk);
        assert!(reopened.limit_file_tools_to_project);
    }
}
