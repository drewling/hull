use std::fs;

use super::*;
use crate::{ShutdownMode, tests::canonical_tempfile as tempfile};

#[test]
fn skill_unavailable_explains_disabled_and_invalid_definitions_without_leaking_content() {
    let project = tempfile::tempdir().expect("temporary project root");
    let user = tempfile::tempdir().expect("temporary user root");
    let disabled = project.path().join(".agents/skills/disabled");
    let invalid = project.path().join(".agents/skills/beta");
    fs::create_dir_all(&disabled).expect("create disabled skill");
    fs::create_dir_all(&invalid).expect("create invalid skill");
    fs::write(
        disabled.join("SKILL.md"),
        "---\nname: disabled\ndescription: Disabled skill.\ndisable-model-invocation: true\n---\nprivate disabled body",
    )
    .expect("write disabled skill");
    fs::write(
        invalid.join("SKILL.md"),
        "---\nname: beta\ndescription: [unclosed\n---\nprivate invalid body",
    )
    .expect("write invalid skill");

    let disabled = load(Some(project.path()), Some(user.path()), "disabled");
    let invalid = load(Some(project.path()), Some(user.path()), "beta");

    for outcome in [&disabled, &invalid] {
        let ToolOutcome::Error { code, message } = outcome else {
            panic!("expected a skill load error, got {outcome:?}");
        };
        assert_eq!(code, "skill_unavailable");
        assert!(!message.contains("private"));
        assert!(!message.contains("SKILL.md"));
    }
    let ToolOutcome::Error { message, .. } = disabled else {
        unreachable!();
    };
    assert!(message.contains("disabled for model invocation"));
    let ToolOutcome::Error { message, .. } = invalid else {
        unreachable!();
    };
    assert!(message.contains("invalid definition"));
}

#[test]
fn missing_skill_suggests_available_matches_without_loading_them() {
    let project = tempfile::tempdir().expect("temporary project root");
    let user = tempfile::tempdir().expect("temporary user root");
    let skill = project.path().join(".agents/skills/review/SKILL.md");
    fs::create_dir_all(skill.parent().expect("skill directory")).expect("create skill folder");
    fs::write(
        skill,
        "---\nname: review\ndescription: Review a pull request.\n---\nprivate body",
    )
    .expect("write skill");

    let outcome = load(Some(project.path()), Some(user.path()), "pull");
    let ToolOutcome::Error { code, message } = outcome else {
        panic!("expected a skill load error");
    };
    assert_eq!(code, "skill_unavailable");
    assert!(message.contains("review"));
    assert!(message.contains("exact name"));
    assert!(!message.contains("private body"));
}

#[tokio::test]
async fn cancelled_skill_worker_stays_accounted_until_shutdown_drain() {
    let root = tempfile::tempdir().expect("temporary runtime root");
    let runtime = crate::Runtime::new(
        crate::Store::open(root.path().join("store.sqlite")).expect("open test store"),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct runtime");
    let cancellation = CancellationToken::new();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let runtime_for_work = runtime.clone();
    let cancellation_for_dispatch = cancellation.clone();
    let dispatch_task = tokio::spawn(async move {
        dispatch(
            cancellation_for_dispatch,
            runtime_for_work.blocking_call(move || {
                let _test_result = started_tx.send(());
                release_rx
                    .blocking_recv()
                    .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
                Ok(ToolOutcome::Success {
                    content: Vec::new(),
                })
            }),
        )
        .await
    });

    started_rx.await.expect("blocking worker should start");
    cancellation.cancel();
    assert_eq!(
        dispatch_task.await.expect("dispatch should return"),
        ToolOutcome::Cancelled
    );
    assert_eq!(
        runtime.inner.store_workers.len(),
        1,
        "the blocking worker must stay tracked after its async waiter is cancelled"
    );

    let shutdown_runtime = runtime.clone();
    let shutdown =
        tokio::spawn(async move { shutdown_runtime.shutdown(ShutdownMode::Drain).await });
    tokio::task::yield_now().await;
    assert!(
        !shutdown.is_finished(),
        "shutdown must wait for the tracked blocking worker"
    );
    let _test_result = release_tx.send(());
    shutdown
        .await
        .expect("shutdown task should finish")
        .expect("shutdown should drain");
}

fn write_skills(root: &std::path::Path, count: usize) {
    for index in 0..count {
        let dir = root.join(format!(".agents/skills/skill-{index:03}"));
        fs::create_dir_all(&dir).expect("create skill folder");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: skill-{index:03}\ndescription: Skill number {index}.\n---\nbody"),
        )
        .expect("write skill");
    }
}

fn listed_names(outcome: &ToolOutcome) -> (Vec<String>, String) {
    let ToolOutcome::Success { content } = outcome else {
        panic!("expected a listing, got {outcome:?}");
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected one text block");
    };
    let names = text
        .lines()
        .filter_map(|line| line.strip_prefix("- "))
        .filter_map(|line| line.split(" [").next())
        .map(str::to_owned)
        .collect();
    (names, text.clone())
}

#[test]
fn skill_listing_continues_until_every_skill_has_been_shown() {
    let project = tempfile::tempdir().expect("temporary project root");
    let user = tempfile::tempdir().expect("temporary user root");
    write_skills(project.path(), 120);
    let registry = SkillRegistry::discover(Some(project.path()), Some(user.path()));

    let mut shown = Vec::new();
    let mut offset = 0;
    loop {
        let (names, text) = listed_names(&invoke_registry(
            &registry,
            false,
            None,
            (None, ""),
            None,
            offset,
        ));
        assert!(!names.is_empty());
        offset += names.len();
        shown.extend(names);
        if !text.contains(&format!("call skill with offset {offset} to continue")) {
            break;
        }
    }

    let mut expected = registry
        .entries()
        .iter()
        .filter(|entry| !entry.disable_model_invocation)
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    assert!(expected.len() > 120);
    shown.sort();
    expected.sort();
    assert_eq!(shown, expected);
}

#[test]
fn skill_search_finds_a_fuzzy_match_without_listing_the_catalog() {
    let project = tempfile::tempdir().expect("temporary project root");
    let skill = project.path().join(".agents/skills/review/SKILL.md");
    fs::create_dir_all(skill.parent().expect("skill directory")).expect("create skill folder");
    fs::write(
        skill,
        "---\nname: review\ndescription: Review a pull request for correctness.\n---\nbody",
    )
    .expect("write skill");
    let registry = SkillRegistry::discover(Some(project.path()), None);

    let (_, text) = listed_names(&invoke_registry(
        &registry,
        false,
        None,
        (None, ""),
        Some("pull request"),
        0,
    ));

    assert!(text.contains("review [project]"));
    assert!(!text.contains("hull-app [Hull]"));
}

#[test]
fn skill_search_continues_with_the_same_query() {
    let project = tempfile::tempdir().expect("temporary project root");
    write_skills(project.path(), 120);
    let registry = SkillRegistry::discover(Some(project.path()), None);

    let (first, first_text) = listed_names(&invoke_registry(
        &registry,
        false,
        None,
        (None, ""),
        Some("skill"),
        0,
    ));
    let (second, second_text) = listed_names(&invoke_registry(
        &registry,
        false,
        None,
        (None, ""),
        Some("skill"),
        first.len(),
    ));

    assert_eq!(first.len(), 50);
    assert_eq!(second.len(), 50);
    assert!(first.iter().all(|name| !second.contains(name)));
    assert!(first_text.contains("same query and offset 50"));
    assert!(second_text.contains("same query and offset 100"));
}

#[tokio::test]
#[expect(
    clippy::await_holding_lock,
    reason = "The held configuration lock proves a plain message never waits for it."
)]
async fn plain_message_looks_up_no_skill_while_every_named_skill_resolves() {
    let root = tempfile::tempdir().expect("temporary runtime root");
    let user = root.path().join("user-skills");
    for name in ["review", "tidy"] {
        let dir = user.join(".agents/skills").join(name);
        fs::create_dir_all(&dir).expect("create skill folder");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Do {name} work.\n---\nbody"),
        )
        .expect("write skill");
    }
    let runtime = crate::Runtime::open_with_tools(
        root.path(),
        Vec::new(),
        Vec::new(),
        vec![crate::ToolRegistration::skill(&user)],
        None,
    )
    .await
    .expect("open runtime");

    let guard = runtime
        .inner
        .skill_config_lock
        .lock()
        .expect("configuration lock");
    let plain = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.invoked_skills(None, "look at https://example.com/review please"),
    )
    .await
    .expect("a plain message must not wait for skill discovery");
    drop(guard);

    assert!(plain.is_empty());
    assert_eq!(
        runtime
            .invoked_skills(None, "please /review this, /tidy it and /review again")
            .await,
        ["review", "tidy"]
    );
}
