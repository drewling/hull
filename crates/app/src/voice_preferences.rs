use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

type DraftKey = (PathBuf, String);

/// Drafts change with every keystroke, so they must not rewrite the preferences file shared with
/// settings and MCP. Legacy drafts remain readable from that file until their next save.
fn composer_drafts_path(preferences_path: &Path) -> PathBuf {
    preferences_path.parent().map_or_else(
        || PathBuf::from("composer-drafts.json"),
        |parent| parent.join("composer-drafts.json"),
    )
}

const DRAFT_KEYS: [&str; 3] = [
    "seat_composer_drafts",
    "seat_command_tokens",
    "seat_schedule_drafts",
];

/// Copies legacy drafts before removing them from preferences. If either write fails, the old
/// source remains readable, so an upgrade never costs the composer text.
fn migrate_legacy_drafts(path: &Path, drafts_path: &Path) -> Result<bool, String> {
    let _file = FILE_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    let legacy = read_preferences(path)?;
    let Some(legacy) = legacy.as_object() else {
        return Err("Preferences file must contain a JSON object".to_owned());
    };
    let drafts: serde_json::Map<_, _> = DRAFT_KEYS
        .iter()
        .filter_map(|key| {
            legacy
                .get(*key)
                .cloned()
                .map(|value| ((*key).to_owned(), value))
        })
        .collect();
    if drafts.is_empty() {
        return Ok(false);
    }
    for (key, drafts) in &drafts {
        if !drafts.is_object() {
            return Err(format!("{key} must contain a JSON object"));
        }
    }
    update_preferences_locked(drafts_path, |saved| {
        for (key, legacy) in drafts {
            let legacy = legacy.as_object().expect("validated before copying");
            let saved = saved
                .entry(key)
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .ok_or_else(|| "Composer drafts must contain JSON objects".to_owned())?;
            for (seat, value) in legacy {
                saved.entry(seat.clone()).or_insert_with(|| value.clone());
            }
        }
        Ok(())
    })?;
    update_preferences_locked(path, |preferences| {
        for key in DRAFT_KEYS {
            preferences.remove(key);
        }
        Ok(())
    })?;
    Ok(true)
}

/// Dismissals written by versions before work records owned this state.
///
/// The values stay in preferences until the runtime has durably imported all of them. Keeping
/// this separate makes a failed or interrupted import safe to retry on the next launch.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct LegacyWorkDismissals {
    pub(crate) set_aside: std::collections::HashSet<hull_core::DecisionId>,
    pub(crate) cleared_results: HashMap<hull_core::ProjectId, hull_core::ClearedResults>,
}

/// Serializes every read-modify-write of a preferences file, so a setting and a draft saved at the
/// same moment cannot overwrite each other. Take it before `PENDING_DRAFTS`.
static FILE_WRITE: Mutex<()> = Mutex::new(());
/// The newest draft per seat that is not on disk yet. A newer entry replaces an older one, and a
/// writer takes entries only while holding `FILE_WRITE`, so an older copy never lands after a newer.
static PENDING_DRAFTS: Mutex<Option<HashMap<DraftKey, SeatComposerDraft>>> = Mutex::new(None);

fn pending_drafts() -> MutexGuard<'static, Option<HashMap<DraftKey, SeatComposerDraft>>> {
    PENDING_DRAFTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VoicePreferences {
    pub hold_to_talk: bool,
    pub appearance: Option<gpui::WindowAppearance>,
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
            keep_awake: flag("keep_awake", false),
            keep_awake_error: None,
            load_error,
            quick_entry_shortcut: flag("quick_entry_shortcut", true),
            hull_mcp_server: hull_core::hull_mcp_server_enabled(&path),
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
            path,
        }
    }

    pub(crate) fn legacy_work_dismissals(&self) -> Option<LegacyWorkDismissals> {
        let dismissals = LegacyWorkDismissals {
            set_aside: self.set_aside.clone(),
            cleared_results: self.cleared_results.clone(),
        };
        (!dismissals.set_aside.is_empty() || !dismissals.cleared_results.is_empty())
            .then_some(dismissals)
    }

    /// Forgets the old copies only after every value has a durable work-record equivalent.
    pub(crate) fn clear_legacy_work_dismissals(&mut self) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            preferences.remove("set_aside");
            preferences.remove("cleared_results");
            Ok(())
        })?;
        self.set_aside.clear();
        self.cleared_results.clear();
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

    pub(crate) fn save_set_aside(
        &mut self,
        ids: std::collections::HashSet<hull_core::DecisionId>,
    ) -> Result<(), String> {
        update_preferences(&self.path, |prefs| {
            prefs.insert("set_aside".into(), serde_json::json!(&ids));
            Ok(())
        })?;
        self.set_aside = ids;
        Ok(())
    }

    pub(crate) fn save_cleared_results(
        &mut self,
        project: hull_core::ProjectId,
        filter: hull_core::ClearedResults,
    ) -> Result<(), String> {
        update_preferences(&self.path, |preferences| {
            let map = preferences
                .entry("cleared_results")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .ok_or("Couldn’t read cleared results.")?;
            if filter == Default::default() {
                map.remove(&project.to_string());
            } else {
                map.insert(project.to_string(), serde_json::json!(&filter));
            }
            Ok(())
        })?;
        self.cleared_results.insert(project, filter);
        Ok(())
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

    pub(crate) fn set_appearance(
        &mut self,
        appearance: Option<gpui::WindowAppearance>,
    ) -> Result<(), String> {
        let value = match appearance {
            None => "system",
            Some(gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight) => "light",
            Some(gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark) => "dark",
        };
        update_preferences(&self.path, |preferences| {
            preferences.insert("appearance".to_owned(), value.into());
            Ok(())
        })?;
        self.appearance = appearance;
        Ok(())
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

pub(crate) async fn import_legacy_work_dismissals(
    runtime: &hull_runtime::Runtime,
    dismissals: LegacyWorkDismissals,
) -> Result<(), hull_runtime::RuntimeError> {
    runtime
        .import_legacy_work_dismissals(dismissals.set_aside, dismissals.cleared_results)
        .await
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

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SeatComposerDraft {
    pub text: String,
    pub schedule: bool,
    pub token: Option<(usize, usize)>,
}

impl SeatComposerDraft {
    pub fn content(&self) -> gpui_component::input::InputContent {
        let content = gpui_component::input::InputContent::new(self.text.clone());
        let Some((start, end)) = self.token else {
            return content;
        };
        let Some(text) = self.text.get(start..end) else {
            return content;
        };
        let label = text.trim_end();
        let token = gpui_component::input::InlineToken::new(label.to_owned(), text.to_owned())
            .with_label(label.to_owned());
        content
            .clone()
            .with_token(start..end, token)
            .unwrap_or(content)
    }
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
    let drafts_path = composer_drafts_path(path);
    let key = seat_draft_key(data_dir, project, seat);
    if let Some(draft) = pending_drafts()
        .as_ref()
        .and_then(|pending| pending.get(&(drafts_path.clone(), key.clone())))
    {
        return Ok((!draft.text.is_empty()).then(|| draft.clone()));
    }
    let preferences = if drafts_path.exists() || migrate_legacy_drafts(path, &drafts_path)? {
        read_preferences(&drafts_path)?
    } else {
        read_preferences(path)?
    };
    let preferences = preferences
        .as_object()
        .ok_or_else(|| "Preferences file must contain a JSON object".to_owned())?;
    let Some(drafts) = preferences.get("seat_composer_drafts") else {
        return Ok(None);
    };
    let drafts = drafts
        .as_object()
        .ok_or_else(|| "Seat composer drafts must contain a JSON object".to_owned())?;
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
            let token = preferences
                .get("seat_command_tokens")
                .and_then(|tokens| tokens.get(&key))
                .and_then(|range| {
                    Some((
                        usize::try_from(range.get(0)?.as_u64()?).ok()?,
                        usize::try_from(range.get(1)?.as_u64()?).ok()?,
                    ))
                });
            Ok(SeatComposerDraft {
                text: text.to_owned(),
                schedule,
                token,
            })
        })
        .transpose()
}

/// Writes the draft now and drops any queued older copy of it, for sends, retries and restores.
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
    let drafts_path = composer_drafts_path(path);
    migrate_legacy_drafts(path, &drafts_path)?;
    let path = drafts_path;
    let key = seat_draft_key(data_dir, project, seat);
    let _file = FILE_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(pending) = pending_drafts().as_mut() {
        pending.remove(&(path.to_owned(), key.clone()));
    }
    update_preferences_locked(&path, |preferences| apply_draft(preferences, key, draft))
}

/// Removes persisted and pending drafts for a deleted project so a reimported project ID cannot
/// recover the old composer's contents.
pub(crate) fn remove_project_seat_composer_drafts(
    path: &Path,
    data_dir: &Path,
    project: hull_core::ProjectId,
) -> Result<(), String> {
    let drafts_path = composer_drafts_path(path);
    migrate_legacy_drafts(path, &drafts_path)?;
    let path = drafts_path;
    let prefix = project_draft_prefix(data_dir, project);
    let _file = FILE_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(pending) = pending_drafts().as_mut() {
        pending.retain(|(queued_path, key), _| queued_path != &path || !key.starts_with(&prefix));
    }
    update_preferences_locked(&path, |preferences| {
        for name in DRAFT_KEYS {
            let empty = if let Some(values) = preferences.get_mut(name) {
                let values = values
                    .as_object_mut()
                    .ok_or_else(|| format!("{name} must contain a JSON object"))?;
                values.retain(|key, _| !key.starts_with(&prefix));
                values.is_empty()
            } else {
                false
            };
            if empty {
                preferences.remove(name);
            }
        }
        Ok(())
    })
}

/// Remembers the newest draft of a seat for `write_queued_seat_drafts`, so typing does not touch
/// the disk.
pub(crate) fn queue_seat_composer_draft(
    path: &Path,
    data_dir: Option<&Path>,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
    draft: SeatComposerDraft,
) {
    if let Some(data_dir) = data_dir {
        let path = composer_drafts_path(path);
        let key = seat_draft_key(data_dir, project, seat);
        pending_drafts()
            .get_or_insert_with(HashMap::new)
            .insert((path, key), draft);
    }
}

pub(crate) fn has_queued_seat_drafts(path: &Path) -> bool {
    let path = composer_drafts_path(path);
    pending_drafts()
        .as_ref()
        .is_some_and(|pending| pending.keys().any(|(queued, _)| queued == &path))
}

/// Check on the UI thread just before quitting. Another writer may have dequeued a new edit
/// while the final flush was returning to the UI.
pub(crate) fn drafts_saved() -> bool {
    let _file = match FILE_WRITE.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return false,
        Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
    };
    pending_drafts().as_ref().is_none_or(HashMap::is_empty)
}

/// Writes every queued draft of `path` in one update. On failure they stay queued, except where a
/// newer draft arrived meanwhile, so the next save retries them.
pub(crate) fn write_queued_seat_drafts(path: &Path) -> Result<(), String> {
    let drafts_path = composer_drafts_path(path);
    migrate_legacy_drafts(path, &drafts_path)?;
    let path = drafts_path;
    let _file = FILE_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    write_queued_seat_drafts_locked(&path)
}

fn write_queued_seat_drafts_locked(path: &Path) -> Result<(), String> {
    let queued = take_queued_seat_drafts_locked(path);
    write_taken_seat_drafts_locked(path, queued)
}

fn take_queued_seat_drafts_locked(path: &Path) -> Vec<(DraftKey, SeatComposerDraft)> {
    let mut queued = Vec::new();
    if let Some(pending) = pending_drafts().as_mut() {
        let keys: Vec<_> = pending
            .keys()
            .filter(|(queued, _)| queued == path)
            .cloned()
            .collect();
        queued.extend(keys.iter().filter_map(|key| pending.remove_entry(key)));
    }
    queued
}

fn write_taken_seat_drafts_locked(
    path: &Path,
    queued: Vec<(DraftKey, SeatComposerDraft)>,
) -> Result<(), String> {
    if queued.is_empty() {
        return Ok(());
    }
    let result = update_preferences_locked(path, |preferences| {
        for ((_, key), draft) in &queued {
            apply_draft(preferences, key.clone(), draft)?;
        }
        Ok(())
    });
    if result.is_err() {
        let mut pending = pending_drafts();
        let pending = pending.get_or_insert_with(HashMap::new);
        for (key, draft) in queued {
            pending.entry(key).or_insert(draft);
        }
    }
    result
}

/// Writes the queued drafts of every preferences file, for quitting.
pub(crate) fn write_all_queued_seat_drafts() -> Result<(), String> {
    let paths: std::collections::HashSet<PathBuf> = pending_drafts()
        .as_ref()
        .map(|pending| pending.keys().map(|(path, _)| path.clone()).collect())
        .unwrap_or_default();
    // Write every file even when one fails, so one bad file does not cost the others' drafts.
    paths
        .into_iter()
        .map(|path| {
            let preferences = path.with_file_name("preferences.json");
            write_queued_seat_drafts(&preferences)
        })
        .fold(Ok(()), Result::and)
}

fn apply_draft(
    preferences: &mut serde_json::Map<String, serde_json::Value>,
    key: String,
    draft: &SeatComposerDraft,
) -> Result<(), String> {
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
    if let Some((start, end)) = draft.token.filter(|_| !draft.text.is_empty()) {
        let tokens = preferences
            .entry("seat_command_tokens".to_owned())
            .or_insert_with(|| serde_json::json!({}));
        tokens
            .as_object_mut()
            .ok_or_else(|| "Seat command tokens must contain a JSON object".to_owned())?
            .insert(key.clone(), serde_json::json!([start, end]));
    } else if let Some(tokens) = preferences.get_mut("seat_command_tokens") {
        let tokens = tokens
            .as_object_mut()
            .ok_or_else(|| "Seat command tokens must contain a JSON object".to_owned())?;
        tokens.remove(&key);
        if tokens.is_empty() {
            preferences.remove("seat_command_tokens");
        }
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
}

fn seat_draft_key(
    data_dir: &Path,
    project: Option<hull_core::ProjectId>,
    seat: hull_core::SeatId,
) -> String {
    match project {
        Some(project) => format!("{}{seat}", project_draft_prefix(data_dir, project)),
        None => format!("{}/hull/{seat}", data_dir.display()),
    }
}

/// The start of every seat draft key in one project.
fn project_draft_prefix(data_dir: &Path, project: hull_core::ProjectId) -> String {
    format!("{}/{project}/", data_dir.display())
}

fn update_preferences(
    path: &Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), String>,
) -> Result<(), String> {
    let _file = FILE_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    update_preferences_locked(path, update)
}

fn update_preferences_locked(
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
        for appearance in [
            Some(gpui::WindowAppearance::Dark),
            Some(gpui::WindowAppearance::Light),
            None,
        ] {
            preferences.set_appearance(appearance).unwrap();
            let reopened = VoicePreferences::load(Some(root.path()));
            assert_eq!(reopened.appearance, appearance);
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
    fn legacy_work_dismissals_survive_an_interrupted_cleanup_and_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let decision = hull_core::DecisionId::new();
        let project = hull_core::ProjectId::new();
        let task = hull_core::TaskId::new();
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "unrelated": "keep",
                "set_aside": [decision],
                "cleared_results": {project.to_string(): {"through": null, "tasks": [task]}},
            }))
            .unwrap(),
        )
        .unwrap();
        let mut preferences = VoicePreferences::load(Some(root.path()));
        let legacy = preferences.legacy_work_dismissals().unwrap();
        assert!(legacy.set_aside.contains(&decision));
        assert_eq!(legacy.cleared_results[&project].tasks, [task]);

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(preferences.clear_legacy_work_dismissals().is_err());
        assert_eq!(preferences.legacy_work_dismissals(), Some(legacy.clone()));

        fs::remove_dir(&path).unwrap();
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "unrelated": "keep",
                "set_aside": [decision],
                "cleared_results": {project.to_string(): {"through": null, "tasks": [task]}},
            }))
            .unwrap(),
        )
        .unwrap();
        preferences.clear_legacy_work_dismissals().unwrap();
        assert_eq!(preferences.legacy_work_dismissals(), None);
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["unrelated"], "keep");
        assert!(saved.get("set_aside").is_none());
        assert!(saved.get("cleared_results").is_none());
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

    #[test]
    fn a_queued_draft_never_overwrites_a_newer_save_and_settings_keep_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let seat = hull_core::SeatId::new();
        let draft = |text: &str| SeatComposerDraft {
            text: text.to_owned(),
            ..SeatComposerDraft::default()
        };
        let data = Some(root.path());
        queue_seat_composer_draft(&path, data, None, seat, draft("typed"));
        assert_eq!(
            load_seat_composer_draft(&path, data, None, seat).unwrap(),
            Some(draft("typed")),
            "an unwritten draft still loads"
        );
        let mut preferences = VoicePreferences::load(data);
        preferences.set_keep_awake(true).unwrap();
        write_all_queued_seat_drafts().unwrap();
        assert!(!has_queued_seat_drafts(&path));
        assert!(VoicePreferences::load(data).keep_awake);
        // A send clears the draft; the older typed text still queued must not come back.
        queue_seat_composer_draft(&path, data, None, seat, draft("typed more"));
        save_seat_composer_draft(&path, data, None, seat, &draft("")).unwrap();
        write_queued_seat_drafts(&path).unwrap();
        assert_eq!(
            load_seat_composer_draft(&path, data, None, seat).unwrap(),
            None
        );
    }

    #[test]
    fn deleting_a_project_removes_its_saved_and_queued_drafts() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let project = hull_core::ProjectId::new();
        let other_project = hull_core::ProjectId::new();
        let seat = hull_core::SeatId::new();
        let other_seat = hull_core::SeatId::new();
        let draft = |text: &str| SeatComposerDraft {
            text: text.to_owned(),
            schedule: true,
            token: Some((0, 1)),
        };
        save_seat_composer_draft(&path, Some(root.path()), Some(project), seat, &draft("a"))
            .unwrap();
        queue_seat_composer_draft(
            &path,
            Some(root.path()),
            Some(project),
            seat,
            draft("queued"),
        );
        save_seat_composer_draft(
            &path,
            Some(root.path()),
            Some(other_project),
            other_seat,
            &draft("keep"),
        )
        .unwrap();

        remove_project_seat_composer_drafts(&path, root.path(), project).unwrap();
        write_queued_seat_drafts(&path).unwrap();

        assert_eq!(
            load_seat_composer_draft(&path, Some(root.path()), Some(project), seat).unwrap(),
            None
        );
        assert_eq!(
            load_seat_composer_draft(&path, Some(root.path()), Some(other_project), other_seat)
                .unwrap(),
            Some(draft("keep"))
        );
    }

    #[test]
    fn final_draft_save_waits_for_a_writer_that_already_dequeued_the_draft() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let seat = hull_core::SeatId::new();
        let draft = SeatComposerDraft {
            text: "typed just before quit".into(),
            ..SeatComposerDraft::default()
        };
        queue_seat_composer_draft(&path, Some(root.path()), None, seat, draft.clone());

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let writer = std::thread::spawn({
            let path = composer_drafts_path(&path);
            move || {
                let _file = FILE_WRITE.lock().unwrap();
                let queued = take_queued_seat_drafts_locked(&path);
                ready_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                write_taken_seat_drafts_locked(&path, queued).unwrap();
            }
        });
        ready_rx.recv().unwrap();
        assert!(!drafts_saved());

        let (final_saved, final_save) = std::sync::mpsc::channel();
        let saver = std::thread::spawn(move || {
            final_saved.send(write_all_queued_seat_drafts()).unwrap();
        });
        queue_seat_composer_draft(
            &path,
            Some(root.path()),
            None,
            seat,
            SeatComposerDraft {
                text: "latest edit".into(),
                ..SeatComposerDraft::default()
            },
        );
        release_tx.send(()).unwrap();
        writer.join().unwrap();
        final_save.recv().unwrap().unwrap();
        saver.join().unwrap();
        assert_eq!(
            load_seat_composer_draft(&path, Some(root.path()), None, seat).unwrap(),
            Some(SeatComposerDraft {
                text: "latest edit".into(),
                ..SeatComposerDraft::default()
            })
        );
    }

    #[test]
    fn legacy_drafts_move_out_of_preferences_before_they_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let seat = hull_core::SeatId::new();
        let key = format!("{}/hull/{seat}", root.path().display());
        fs::write(
            &path,
            serde_json::json!({
                "appearance": "dark",
                "seat_composer_drafts": { key.clone(): "kept draft" },
            })
            .to_string(),
        )
        .unwrap();

        assert_eq!(
            load_seat_composer_draft(&path, Some(root.path()), None, seat).unwrap(),
            Some(SeatComposerDraft {
                text: "kept draft".into(),
                ..SeatComposerDraft::default()
            })
        );
        let preferences = read_preferences(&path).unwrap();
        assert_eq!(preferences["appearance"], "dark");
        assert!(preferences.get("seat_composer_drafts").is_none());
        assert_eq!(
            read_preferences(&composer_drafts_path(&path)).unwrap()["seat_composer_drafts"][key],
            "kept draft"
        );
    }

    #[test]
    fn malformed_legacy_drafts_are_not_removed_during_migration() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        let legacy = serde_json::json!({
            "appearance": "dark",
            "seat_composer_drafts": { "seat": "kept draft" },
            "seat_schedule_drafts": true,
        });
        fs::write(&path, legacy.to_string()).unwrap();

        let error = migrate_legacy_drafts(&path, &composer_drafts_path(&path)).unwrap_err();
        assert!(error.contains("seat_schedule_drafts"));
        assert_eq!(read_preferences(&path).unwrap(), legacy);
        assert!(!composer_drafts_path(&path).exists());
    }
}
