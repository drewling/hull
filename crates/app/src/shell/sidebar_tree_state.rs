//! Remember explicit sidebar tree choices without changing the project's data.

use std::{collections::BTreeMap, fs, path::PathBuf};

pub(super) struct SidebarTreeState {
    choices: BTreeMap<String, bool>,
    path: PathBuf,
    load_error: Option<String>,
}

impl gpui::Global for SidebarTreeState {}

impl SidebarTreeState {
    pub(super) fn load(path: PathBuf) -> Self {
        let (choices, load_error) = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(choices) => (choices, None),
                Err(error) => (BTreeMap::new(), Some(error.to_string())),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (BTreeMap::new(), None),
            Err(error) => (BTreeMap::new(), Some(error.to_string())),
        };
        Self {
            choices,
            path,
            load_error,
        }
    }

    pub(super) fn is_open(&self, key: &str, default_open: bool) -> bool {
        self.choices.get(key).copied().unwrap_or(default_open)
    }

    pub(super) fn set_open(&mut self, key: String, open: bool) -> Result<(), String> {
        let choices = {
            let mut choices = self.choices.clone();
            choices.insert(key, open);
            choices
        };
        // Keep a corrupt or unreadable owner file intact rather than replacing it.
        if let Some(error) = &self.load_error {
            return Err(format!("Couldn't remember sidebar expansion: {error}"));
        }
        let bytes = serde_json::to_vec_pretty(&choices).map_err(|error| error.to_string())?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let pending = self.path.with_extension("json.pending");
        fs::write(&pending, bytes).map_err(|error| error.to_string())?;
        fs::rename(&pending, &self.path).map_err(|error| error.to_string())?;
        self.choices = choices;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::SidebarTreeState;

    #[test]
    fn explicit_group_choices_survive_reload_without_leaking_between_projects() {
        let directory = tempfile::tempdir().expect("temporary settings directory");
        let path = directory.path().join("sidebar.json");
        let mut state = SidebarTreeState::load(path.clone());
        assert!(state.is_open("project-a/seats", true));
        state
            .set_open("project-a/seats".into(), false)
            .expect("save collapse");
        state
            .set_open("project-a/pod-a".into(), true)
            .expect("save expansion");
        let reloaded = SidebarTreeState::load(path);
        assert!(!reloaded.is_open("project-a/seats", true));
        assert!(reloaded.is_open("project-a/pod-a", false));
        assert!(reloaded.is_open("project-b/seats", true));
        assert!(!reloaded.is_open("project-b/pod-a", false));
    }

    #[test]
    fn malformed_saved_choices_are_not_overwritten_by_a_toggle() {
        let directory = tempfile::tempdir().expect("temporary settings directory");
        let path = directory.path().join("sidebar.json");
        std::fs::write(&path, b"unfinished owner content").expect("seed malformed file");
        let mut state = SidebarTreeState::load(path.clone());
        assert!(state.set_open("project-a/seats".into(), false).is_err());
        assert_eq!(
            std::fs::read(path).expect("preserved file"),
            b"unfinished owner content"
        );
        assert!(state.is_open("project-a/seats", true));
    }
}
