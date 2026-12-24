use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use crate::app_icon::AppIcon;

/// Composer drafts saved here by versions before the Store owned them.
const DRAFT_KEYS: [&str; 3] = [
    "seat_composer_drafts",
    "seat_command_tokens",
    "seat_schedule_drafts",
];

/// Dismissals and composer drafts written by versions before the Store owned this state.
///
/// The values stay in preferences until the runtime has durably imported all of them. Keeping
/// this separate makes a failed or interrupted import safe to retry on the next launch.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct LegacyPreferences {
    pub(crate) set_aside: std::collections::HashSet<hull_core::DecisionId>,
    pub(crate) cleared_results: HashMap<hull_core::ProjectId, hull_core::ClearedResults>,
    pub(crate) composer_drafts: Vec<(hull_core::SeatId, hull_core::ComposerDraft)>,
}

/// Serializes every read-modify-write of a preferences file, so two settings saved at the same
/// moment cannot overwrite each other.
static FILE_WRITE: Mutex<()> = Mutex::new(());
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VoicePreferences {
    pub hold_to_talk: bool,
    pub appearance: Option<gpui::WindowAppearance>,
    /// `None` follows macOS.
    pub increase_contrast: Option<bool>,
    /// `None` follows macOS.
    pub reduce_transparency: Option<bool>,
    pub app_icon: AppIcon,
    /// Hold a plugged-in Mac awake while seats work. Off until the user opts in.
    pub keep_awake: bool,
    /// Why the last Keep Mac awake save failed, for every surface that toggles it.
    pub keep_awake_error: Option<String>,
    /// A broken preferences file remains untouched until the person repairs it.
    pub load_error: Option<String>,
    /// The global shortcut that opens Quick Entry from any app. On until the user turns it off.
    pub quick_entry_shortcut: bool,
    /// Lets other local apps use the running team through `hull mcp`. Off until the user opts in;
    /// `hull mcp` reads the same key from this file.
    pub hull_mcp_server: bool,
    /// Deliver a message to a busy seat at its next model boundary by default.
    pub steer_busy_messages: bool,
    /// The Away interval whose briefing the user cleared; the next interval shows its own.
    pub dismissed_away_briefing: Option<String>,
    /// The page zoom of the main window, 1 for normal size.
    pub ui_zoom: f32,
    pub set_aside: std::collections::HashSet<hull_core::DecisionId>,
    pub cleared_results: HashMap<hull_core::ProjectId, hull_core::ClearedResults>,
    legacy_composer_drafts: Vec<(hull_core::SeatId, hull_core::ComposerDraft)>,
    path: PathBuf,
}

impl gpui::Global for VoicePreferences {}

impl VoicePreferences {
    pub(crate) fn load(data_dir: Option<&Path>) -> Self {
        let path = preferences_path(data_dir);
        let (preferences, load_error) = match read_preferences(&path) {
            Ok(preferences) => (preferences, None),
            Err(error) => (serde_json::json!({}), Some(error)),
        };
        let flag = |key: &str, default: bool| {
            preferences
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(default)
        };
        let appearance = match preferences
            .get("appearance")
            .and_then(|value| value.as_str())
        {
            Some("light") => Some(gpui::WindowAppearance::Light),
            Some("dark") => Some(gpui::WindowAppearance::Dark),
            _ => None,
        };
        Self {
            hold_to_talk: flag("hold_to_talk", true),
            appearance,
            increase_contrast: preferences
                .get("increase_contrast")
                .and_then(serde_json::Value::as_bool),
            reduce_transparency: preferences
                .get("reduce_transparency")
                .and_then(serde_json::Value::as_bool),
            app_icon: preferences
                .get("app_icon")
                .and_then(serde_json::Value::as_str)
                .and_then(|name| AppIcon::ALL.into_iter().find(|icon| icon.name() == name))
                .unwrap_or_default(),
            keep_awake: flag("keep_awake", false),
            keep_awake_error: None,
            load_error,
            quick_entry_shortcut: flag("quick_entry_shortcut", true),
            hull_mcp_server: flag("hull_mcp_server", false),
            steer_busy_messages: flag("steer_busy_messages", true),
            dismissed_away_briefing: preferences
                .get("dismissed_away_briefing")
                .and_then(|value| value.as_str())
                .map(str::to_owned),
            cleared_results: preferences
                .get("cleared_results")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            set_aside: preferences
                .get("set_aside")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            ui_zoom: preferences
                .get("ui_zoom")
                .and_then(serde_json::Value::as_f64)
                .map_or(1., |zoom| zoom as f32),
            legacy_composer_drafts: legacy_composer_drafts(&preferences),
            path,
        }
    }

    pub(crate) fn legacy(&self) -> Option<LegacyPreferences> {
        let legacy = LegacyPreferences {
            set_aside: self.set_aside.clone(),
            cleared_results: self.cleared_results.clone(),
            composer_drafts: self.legacy_composer_drafts.clone(),
        };
        (!legacy.set_aside.is_empty()
            || !legacy.cleared_results.is_empty()
            || !legacy.composer_drafts.is_empty())
        .then_some(legacy)
    }

    /// Forgets the old copies only after every value has a durable work-record equivalent.
    pub(crate) fn clear_legacy(&mut self) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            for key in ["set_aside", "cleared_results"]
                .into_iter()
                .chain(DRAFT_KEYS)
            {
                preferences.remove(key);
            }
            Ok(())
        })?;
        self.set_aside.clear();
        self.cleared_results.clear();
        self.legacy_composer_drafts.clear();
        Ok(())
    }

    /// Hides the briefing for this session even when saving it fails.
    pub(crate) fn dismiss_away_briefing(&mut self, interval: String) -> Result<(), String> {
        self.dismissed_away_briefing = Some(interval.clone());
        update_preferences(&self.path, |preferences| {
            preferences.insert("dismissed_away_briefing".to_owned(), interval.into());
            Ok(())
        })
    }

    pub(crate) fn set_ui_zoom(&mut self, zoom: f32) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            preferences.insert("ui_zoom".to_owned(), zoom.into());
            Ok(())
        })?;
        self.ui_zoom = zoom;
        Ok(())
    }

    pub(crate) fn set_quick_entry_shortcut(&mut self, enabled: bool) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            preferences.insert("quick_entry_shortcut".to_owned(), enabled.into());
            Ok(())
        })?;
        self.quick_entry_shortcut = enabled;
        Ok(())
    }

    pub(crate) fn set_hull_mcp_server(&mut self, enabled: bool) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            preferences.insert("hull_mcp_server".to_owned(), enabled.into());
            Ok(())
        })?;
        self.hull_mcp_server = enabled;
        Ok(())
    }

    pub(crate) fn set_steer_busy_messages(&mut self, enabled: bool) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            preferences.insert("steer_busy_messages".to_owned(), enabled.into());
            Ok(())
        })?;
        self.steer_busy_messages = enabled;
        Ok(())
    }

    pub(crate) fn set_keep_awake(&mut self, enabled: bool) -> Result<(), String> {
        let saved = update_preferences(&self.path, |preferences| {
            preferences.insert("keep_awake".to_owned(), enabled.into());
            Ok(())
        });
        if saved.is_ok() {
            self.keep_awake = enabled;
        }
        self.keep_awake_error = saved.as_ref().err().cloned();
        #[cfg(target_os = "macos")]
        crate::keep_awake::notify_desktop_changed();
        saved
    }

    /// The Appearance setters keep the choice for this session even when saving it fails.
    pub(crate) fn set_appearance(
        &mut self,
        appearance: Option<gpui::WindowAppearance>,
    ) -> Result<(), String> {
        self.appearance = appearance;
        let value = match appearance {
            None => "system",
            Some(gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight) => "light",
            Some(gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark) => "dark",
        };
        self.save_value("appearance", value.into())
    }

    pub(crate) fn set_increase_contrast(&mut self, enabled: bool) -> Result<(), String> {
        self.increase_contrast = Some(enabled);
        self.save_value("increase_contrast", enabled.into())
    }

    pub(crate) fn set_reduce_transparency(&mut self, enabled: bool) -> Result<(), String> {
        self.reduce_transparency = Some(enabled);
        self.save_value("reduce_transparency", enabled.into())
    }

    pub(crate) fn set_app_icon(&mut self, icon: AppIcon) -> Result<(), String> {
        self.app_icon = icon;
        self.save_value("app_icon", icon.name().into())
    }

    fn save_value(&self, key: &str, value: serde_json::Value) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            preferences.insert(key.to_owned(), value);
            Ok(())
        })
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

fn save_hold_to_talk(path: &Path, enabled: bool) -> Result<(), String> {
    update_preferences(path, |preferences| {
        preferences.insert("hold_to_talk".to_owned(), serde_json::Value::Bool(enabled));
        Ok(())
    })
}

/// Drafts that versions before the Store saved here, keyed by a path that ends in the seat ID.
fn legacy_composer_drafts(
    preferences: &serde_json::Value,
) -> Vec<(hull_core::SeatId, hull_core::ComposerDraft)> {
    let Some(drafts) = preferences
        .get("seat_composer_drafts")
        .and_then(serde_json::Value::as_object)
    else {
        return Vec::new();
    };
    drafts
        .iter()
        .filter_map(|(key, text)| {
            let seat = serde_json::from_value(key.rsplit('/').next()?.into()).ok()?;
            let token = preferences
                .get("seat_command_tokens")
                .and_then(|tokens| tokens.get(key))
                .and_then(|range| {
                    Some((
                        usize::try_from(range.get(0)?.as_u64()?).ok()?,
                        usize::try_from(range.get(1)?.as_u64()?).ok()?,
                    ))
                });
            let schedule = preferences
                .get("seat_schedule_drafts")
                .and_then(|schedules| schedules.get(key))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            Some((
                seat,
                hull_core::ComposerDraft {
                    text: text.as_str()?.to_owned(),
                    schedule,
                    token,
                },
            ))
        })
        .collect()
}

fn update_preferences(
    path: &Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), String>,
) -> Result<(), String> {
    let _file = FILE_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    let parent = path
        .parent()
        .ok_or_else(|| "Preferences path has no parent directory".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut content = read_preferences(path)?;
    let Some(preferences) = content.as_object_mut() else {
        return Err("Preferences file must contain a JSON object".to_owned());
    };
    update(preferences)?;
    let bytes = serde_json::to_vec(&content).map_err(|error| error.to_string())?;
    // Unique atomic replacement prevents torn JSON, but concurrent instances can still lose updates.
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

    #[test]
    fn appearance_reopens_and_preserves_other_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        fs::write(&path, br#"{"hold_to_talk":false,"unrelated":"keep"}"#).unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        assert_eq!(preferences.appearance, None);
        assert_eq!(preferences.increase_contrast, None);
        assert_eq!(preferences.reduce_transparency, None);
        for appearance in [
            Some(gpui::WindowAppearance::Dark),
            Some(gpui::WindowAppearance::Light),
            None,
        ] {
            preferences.set_appearance(appearance).unwrap();
            preferences.set_app_icon(AppIcon::Ember).unwrap();
            preferences.set_increase_contrast(true).unwrap();
            preferences.set_reduce_transparency(false).unwrap();
            let reopened = VoicePreferences::load(Some(root.path()));
            assert_eq!(reopened.appearance, appearance);
            assert_eq!(reopened.app_icon, AppIcon::Ember);
            assert_eq!(reopened.increase_contrast, Some(true));
            assert_eq!(reopened.reduce_transparency, Some(false));
            assert!(!reopened.hold_to_talk);
        }
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["unrelated"], "keep");
    }

    #[test]
    fn the_quick_entry_shortcut_is_on_until_turned_off_and_reopens_as_saved() {
        let root = tempfile::tempdir().unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        assert!(preferences.quick_entry_shortcut);
        preferences.set_quick_entry_shortcut(false).unwrap();
        assert!(!VoicePreferences::load(Some(root.path())).quick_entry_shortcut);
        preferences.set_quick_entry_shortcut(true).unwrap();
        assert!(VoicePreferences::load(Some(root.path())).quick_entry_shortcut);
    }

    #[test]
    fn one_malformed_value_keeps_its_default_and_leaves_the_others() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        fs::write(
            &path,
            br#"{"hold_to_talk":"yes","appearance":"dark","keep_awake":true}"#,
        )
        .unwrap();
        let preferences = VoicePreferences::load(Some(root.path()));
        assert!(preferences.hold_to_talk);
        assert_eq!(preferences.appearance, Some(gpui::WindowAppearance::Dark));
        assert!(preferences.keep_awake);
        assert!(preferences.quick_entry_shortcut);
        fs::write(&path, b"{not json").unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        assert!(preferences.hold_to_talk && !preferences.keep_awake);
        assert!(preferences.load_error.is_some());
        assert!(preferences.set_keep_awake(true).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{not json");
    }

    #[test]
    fn keep_awake_is_off_until_chosen_and_reopens_as_saved() {
        let root = tempfile::tempdir().unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        assert!(!preferences.keep_awake);
        preferences.set_keep_awake(true).unwrap();
        assert!(VoicePreferences::load(Some(root.path())).keep_awake);
    }

    #[test]
    fn a_failed_keep_awake_save_keeps_the_saved_value_and_the_reason_until_a_save_works() {
        let root = tempfile::tempdir().unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        let path = root.path().join("preferences.json");
        fs::create_dir(&path).unwrap();
        assert!(preferences.set_keep_awake(true).is_err());
        assert!(!preferences.keep_awake && preferences.keep_awake_error.is_some());
        fs::remove_dir(&path).unwrap();
        preferences.set_keep_awake(true).unwrap();
        assert!(preferences.keep_awake && preferences.keep_awake_error.is_none());
    }

    #[test]
    fn legacy_dismissals_and_drafts_survive_an_interrupted_cleanup_and_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let decision = hull_core::DecisionId::new();
        let project = hull_core::ProjectId::new();
        let task = hull_core::TaskId::new();
        let seat = hull_core::SeatId::new();
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "unrelated": "keep",
                "set_aside": [decision],
                "cleared_results": {project.to_string(): {"through": null, "tasks": [task]}},
                "seat_composer_drafts": {format!("/data/{project}/{seat}"): "kept draft"},
                "seat_command_tokens": {format!("/data/{project}/{seat}"): [0, 4]},
                "seat_schedule_drafts": {format!("/data/{project}/{seat}"): true},
            }))
            .unwrap(),
        )
        .unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        let legacy = preferences.legacy().unwrap();
        assert!(legacy.set_aside.contains(&decision));
        assert_eq!(legacy.cleared_results[&project].tasks, [task]);
        assert_eq!(
            legacy.composer_drafts,
            [(
                seat,
                hull_core::ComposerDraft {
                    text: "kept draft".into(),
                    schedule: true,
                    token: Some((0, 4)),
                }
            )]
        );

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(preferences.clear_legacy().is_err());
        assert_eq!(preferences.legacy(), Some(legacy.clone()));

        fs::remove_dir(&path).unwrap();
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "unrelated": "keep",
                "set_aside": [decision],
                "cleared_results": {project.to_string(): {"through": null, "tasks": [task]}},
                "seat_composer_drafts": {format!("/data/{project}/{seat}"): "kept draft"},
            }))
            .unwrap(),
        )
        .unwrap();
        preferences.clear_legacy().unwrap();
        assert_eq!(preferences.legacy(), None);
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["unrelated"], "keep");
        assert!(saved.get("set_aside").is_none());
        assert!(saved.get("cleared_results").is_none());
        assert!(saved.get("seat_composer_drafts").is_none());
    }

    #[test]
    fn preference_updates_preserve_existing_keys_and_unrelated_temp_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let old_temporary = root.path().join("preferences.json.tmp");
        fs::write(&path, br#"{"unrelated":"preserve"}"#).unwrap();
        fs::write(&old_temporary, b"do not replace").unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        preferences.set_hold_to_talk(false).unwrap();
        preferences.set_steer_busy_messages(false).unwrap();
        preferences.set_hold_to_talk(true).unwrap();
        preferences.set_hold_to_talk(false).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["unrelated"], "preserve");
        assert_eq!(saved["hold_to_talk"], false);
        assert_eq!(saved["steer_busy_messages"], false);
        assert_eq!(fs::read(old_temporary).unwrap(), b"do not replace");
        assert!(!VoicePreferences::load(Some(root.path())).hold_to_talk);
        assert!(!VoicePreferences::load(Some(root.path())).steer_busy_messages);
    }
}
