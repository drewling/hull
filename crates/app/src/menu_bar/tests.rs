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
