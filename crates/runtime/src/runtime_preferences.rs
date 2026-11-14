use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileToolLimitPreference {
    Disabled,
    Enabled,
    Invalid,
}

impl FileToolLimitPreference {
    pub fn is_enabled(self) -> bool {
        !matches!(self, Self::Disabled)
    }

    pub fn needs_recovery(self) -> bool {
        matches!(self, Self::Invalid)
    }
}

pub fn load_file_tool_limit_preference(preferences_path: &Path) -> FileToolLimitPreference {
    let bytes = match fs::read(preferences_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return FileToolLimitPreference::Disabled;
        }
        Err(_) => return FileToolLimitPreference::Invalid,
    };
    let Ok(serde_json::Value::Object(preferences)) =
        serde_json::from_slice::<serde_json::Value>(&bytes)
    else {
        return FileToolLimitPreference::Invalid;
    };
    match preferences.get("limit_file_tools_to_project") {
        None | Some(serde_json::Value::Bool(false)) => FileToolLimitPreference::Disabled,
        Some(serde_json::Value::Bool(true)) => FileToolLimitPreference::Enabled,
        Some(_) => FileToolLimitPreference::Invalid,
    }
}

pub(crate) fn load_limit_preference(artifact_root: &Path) -> FileToolLimitPreference {
    let settings_directory = if artifact_root
        .file_name()
        .is_some_and(|name| name == "artifacts")
    {
        artifact_root.parent().unwrap_or(artifact_root)
    } else {
        artifact_root
    };
    load_file_tool_limit_preference(&settings_directory.join("preferences.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Runtime, Store};

    #[test]
    fn persisted_limit_defaults_off_and_loads_from_the_data_directory() {
        let scratch = tempfile::tempdir().unwrap();
        let artifact_root = scratch.path().join("artifacts");
        fs::create_dir(&artifact_root).unwrap();
        assert_eq!(
            load_limit_preference(&artifact_root),
            FileToolLimitPreference::Disabled
        );
        fs::write(
            scratch.path().join("preferences.json"),
            r#"{"limit_file_tools_to_project":true}"#,
        )
        .unwrap();
        assert_eq!(
            load_limit_preference(&artifact_root),
            FileToolLimitPreference::Enabled
        );
    }

    #[test]
    fn preference_loader_fails_closed_on_malformed_unreadable_and_wrong_type() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        assert_eq!(
            load_file_tool_limit_preference(&path),
            FileToolLimitPreference::Disabled
        );
        fs::write(&path, r#"{"hold_to_talk":true}"#).unwrap();
        assert_eq!(
            load_file_tool_limit_preference(&path),
            FileToolLimitPreference::Disabled
        );
        fs::write(&path, b"not json").unwrap();
        assert_eq!(
            load_file_tool_limit_preference(&path),
            FileToolLimitPreference::Invalid
        );
        fs::write(&path, r#"{"limit_file_tools_to_project":"yes"}"#).unwrap();
        assert_eq!(
            load_file_tool_limit_preference(&path),
            FileToolLimitPreference::Invalid
        );
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(
            load_file_tool_limit_preference(&path),
            FileToolLimitPreference::Invalid
        );
    }

    fn runtime_file_limit_state_for_preferences(preferences: Option<&[u8]>) -> (bool, bool) {
        let root = tempfile::tempdir().unwrap();
        if let Some(preferences) = preferences {
            fs::write(root.path().join("preferences.json"), preferences).unwrap();
        }
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        (
            runtime.file_tools_limited_to_project(),
            runtime.file_tool_limit_needs_recovery(),
        )
    }

    #[test]
    fn public_runtime_defaults_off_only_for_missing_or_valid_unset_preference() {
        assert_eq!(
            runtime_file_limit_state_for_preferences(None),
            (false, false)
        );
        assert_eq!(
            runtime_file_limit_state_for_preferences(Some(br#"{"hold_to_talk":true}"#)),
            (false, false)
        );
        assert_eq!(
            runtime_file_limit_state_for_preferences(Some(
                br#"{"limit_file_tools_to_project":false}"#
            )),
            (false, false)
        );
        assert_eq!(
            runtime_file_limit_state_for_preferences(Some(b"not json")),
            (true, true)
        );
        assert_eq!(
            runtime_file_limit_state_for_preferences(Some(
                br#"{"limit_file_tools_to_project":"yes"}"#
            )),
            (true, true)
        );
    }

    #[test]
    fn applying_a_saved_value_clears_startup_recovery_state() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("preferences.json"), b"not json").unwrap();
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();

        assert!(runtime.file_tools_limited_to_project());
        assert!(runtime.file_tool_limit_needs_recovery());
        runtime.set_file_tools_limited_to_project(false);
        assert!(!runtime.file_tools_limited_to_project());
        assert!(!runtime.file_tool_limit_needs_recovery());
    }
}
