use super::*;

#[test]
fn working_seat_labels_follow_identity_and_keep_long_names() {
    let (a, b, idle) = (SeatId::new(), SeatId::new(), SeatId::new());
    let rows = |working: &[SeatId]| {
        seat_rows(
            "Hull",
            working,
            [
                (b, "Reviewer".into()),
                (a, "Builder".into()),
                (idle, "Idle".into()),
            ]
            .into_iter(),
        )
    };
    assert_eq!(rows(&[a])[0].title, "Hull · Builder");
    assert_eq!(rows(&[b])[0].title, "Hull · Reviewer");
    assert_eq!(rows(&[a, b])[0].title, "Hull · Builder, Reviewer");
    assert!(rows(&[]).is_empty());
    let long = "設計".repeat(40);
    let other = seat_rows(
        "Docs",
        &[a, b],
        [(a, "Builder".into()), (b, long.clone())].into_iter(),
    );
    assert_eq!(other[0].title, "Docs · Builder");
    assert!(other[1].title.ends_with('…'));
    assert_eq!(other[1].full, format!("Docs · {long}"));
}

#[test]
fn renaming_a_busy_seat_refreshes_only_its_project() {
    let project = ProjectId::new();
    let other = ProjectId::new();
    let seat = SeatId::new();
    let current = Snapshot {
        working: BTreeMap::from([
            (Some(project), vec![seat]),
            (Some(other), vec![SeatId::new()]),
        ]),
        ..Default::default()
    };
    let mut shown = Some(current.clone());
    let label = |name: &str| seat_rows("Hull", &[seat], [(seat, name.to_owned())].into_iter());
    let mut rows = label("Builder");
    invalidate_roster(
        &mut shown,
        hull_runtime::RuntimeChange::Data {
            project: Some(project),
            decision: None,
        },
    );
    let old = shown.unwrap();
    assert!(old.working.contains_key(&Some(project)));
    assert_eq!(
        old.working.get(&Some(other)),
        current.working.get(&Some(other))
    );
    if old.working.get(&Some(project)) != current.working.get(&Some(project)) {
        rows = label("Reviewer");
    }
    assert_eq!(rows[0].title, "Hull · Reviewer");
}
