use std::{path::Path, time::Duration};

use crate::voice_preferences::{preferences_path, read_preferences, update_preferences};

pub(crate) struct IdlePreferences {
    pub(crate) after: Duration,
    pub(crate) error: Option<String>,
}

impl gpui::Global for IdlePreferences {}

impl Default for IdlePreferences {
    fn default() -> Self {
        match load_idle_after(&preferences_path()) {
            Ok(after) => Self { after, error: None },
            Err(error) => Self {
                after: Duration::from_secs(300),
                error: Some(error),
            },
        }
    }
}

impl IdlePreferences {
    pub(crate) fn set_minutes(&mut self, path: &Path, minutes: u64) {
        match save_idle_after(path, minutes) {
            Ok(()) => {
                self.after = Duration::from_secs(minutes * 60);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

fn load_idle_after(path: &Path) -> Result<Duration, String> {
    let preferences = read_preferences(path)?;
    let preferences = preferences
        .as_object()
        .ok_or_else(|| "Preferences file must contain a JSON object".to_owned())?;
    let Some(value) = preferences.get("idle_after_minutes") else {
        return Ok(Duration::from_secs(300));
    };
    let minutes = value
        .as_u64()
        .filter(|minutes| matches!(minutes, 1 | 5 | 15 | 60))
        .ok_or_else(|| "Idle timeout must be 1, 5, 15 or 60 minutes".to_owned())?;
    Ok(Duration::from_secs(minutes * 60))
}

fn save_idle_after(path: &Path, minutes: u64) -> Result<(), String> {
    if !matches!(minutes, 1 | 5 | 15 | 60) {
        return Err("Idle timeout must be 1, 5, 15 or 60 minutes".to_owned());
    }
    update_preferences(path, |preferences| {
        preferences.insert("idle_after_minutes".to_owned(), minutes.into());
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_timeout_persists_without_replacing_drafts_or_voice_preferences() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        let other =
            serde_json::json!({"hold_to_talk": false, "seat_composer_drafts": {"seat": "draft"}});
        std::fs::write(&path, serde_json::to_vec(&other).unwrap()).unwrap();
        let mut preferences = IdlePreferences {
            after: Duration::from_secs(300),
            error: None,
        };
        preferences.set_minutes(&path, 15);
        assert!(preferences.error.is_none());
        assert_eq!(load_idle_after(&path).unwrap(), Duration::from_secs(900));
        let saved = read_preferences(&path).unwrap();
        assert_eq!(saved.get("hold_to_talk"), other.get("hold_to_talk"));
        assert_eq!(
            saved.get("seat_composer_drafts"),
            other.get("seat_composer_drafts")
        );
    }

    #[test]
    fn rejected_or_failed_idle_timeout_save_keeps_the_effective_timeout() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        let mut preferences = IdlePreferences {
            after: Duration::from_secs(300),
            error: None,
        };
        preferences.set_minutes(&path, 0);
        assert!(preferences.error.is_some());
        assert!(!path.exists());
        std::fs::write(&path, "not json").unwrap();
        preferences.set_minutes(&path, 15);
        assert!(preferences.error.is_some());
        assert_eq!(preferences.after, Duration::from_secs(300));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "not json");
    }
}
