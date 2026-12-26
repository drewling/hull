#[test]
fn descriptions_are_fixed_and_unknown_names_are_redacted() {
    assert_eq!(
        super::description("project.list_active_work"),
        Some("Checking active work")
    );
    assert_eq!(
        super::description("project.list_retained_worktrees"),
        Some("Checking retained worktrees")
    );
    assert_eq!(
        super::description("project.read_file"),
        Some("Reading a file")
    );
    for name in [
        "",
        "mcp__private_server__private_tool",
        "project.read_file /private/secret",
        "project.read_file\nsecret",
    ] {
        assert_eq!(super::description(name), None);
    }
}

#[tokio::test]
async fn rejected_presentation_does_not_disable_the_next_install() {
    let registry = std::sync::Arc::new(super::ToolActivityRegistry::default());
    let mut surface = registry.register_skill_install_surface();

    let first_registry = registry.clone();
    let first = tokio::spawn(async move {
        first_registry
            .present_skill_install(
                "/skills/first".to_owned(),
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    let presentation = surface.recv().await.expect("first presentation");
    assert_eq!(presentation.destination(), "/skills/first");
    drop(presentation);
    assert!(!first.await.unwrap());

    let cancellation = tokio_util::sync::CancellationToken::new();
    let second_registry = registry.clone();
    let second = tokio::spawn(async move {
        second_registry
            .present_skill_install("/skills/second".to_owned(), &cancellation)
            .await
    });
    let presentation = surface.recv().await.expect("second presentation");
    assert_eq!(presentation.destination(), "/skills/second");
    presentation.acknowledge();
    assert!(second.await.unwrap());
}
