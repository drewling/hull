//! Real binary sends with isolated, absent local OAuth profiles. No credentials are provisioned.
use hull_core::{DomainEvent, EventCursor, ProjectId};
use hull_store::Store;
use serde_json::json;
use std::{fs, process::Command};

#[test]
fn cli_send_reports_missing_oauth_profile_without_partial_answer() {
    for (provider, auth, endpoint, model) in [
        (
            "openai",
            "openai_siwc",
            "https://api.openai.com/v1",
            "gpt-6",
        ),
        (
            "anthropic",
            "anthropic_subscription_oauth",
            "https://api.anthropic.com",
            "claude-haiku-5-5",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let home = root.path().join("home");
        let project = root.path().join("project");
        for directory in [&data, &home, &project] {
            fs::create_dir(directory).unwrap();
        }
        fs::write(
            data.join("provider-routes.json"),
            json!({
                "default_route":"main", "routes":[{"id":"main", "provider_id":"fixture",
                    "provider":provider,"auth":auth,"endpoint":endpoint,"model":model}]
            })
            .to_string(),
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_hull"))
            .current_dir(&project)
            .env("HOME", &home)
            .env("HULL_DATA_DIR", &data)
            .args(["-p", "hi"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("no saved sign-in profile for this OAuth route"),
            "{stderr}"
        );
        assert!(stderr.contains("hull auth login"));
        assert!(stderr.contains("full request saved"));
        assert!(stderr.contains("before deciding whether to retry"));
        assert!(!stderr.contains("expired"));
        assert!(output.stdout.is_empty());
        assert!(!data.join("provider-auth.json").exists());
        assert!(!data.join("oauth-refresh-locks").exists());
        let project_id = ProjectId::from_uuid(
            fs::read_to_string(data.join("project-id"))
                .unwrap()
                .trim()
                .parse()
                .unwrap(),
        );
        let store = Store::open(data.join("hull.sqlite")).unwrap();
        let events = store
            .events_after(project_id, EventCursor::ZERO, 1000)
            .unwrap();
        assert!(
            events
                .events
                .iter()
                .any(|entry| matches!(entry.event, DomainEvent::TaskCreated { .. }))
        );
        assert!(
            !events
                .events
                .iter()
                .any(|entry| matches!(entry.event, DomainEvent::TranscriptCommitted { .. }))
        );
    }
}
