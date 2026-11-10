use super::*;

#[test]
fn provisional_output_resets_text_and_sequence_on_attempt_change() {
    let earlier = AttemptId::FIRST;
    let current = earlier.next().unwrap();

    let mut text = "superseded output".to_owned();
    let mut displayed_attempt = Some(earlier);
    let mut last_sequence = 4;
    assert!(append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(current),
            attempt: current,
            sequence: 1,
            delta: "new attempt",
        },
    ));
    assert_eq!(text, "new attempt");
    assert_eq!(displayed_attempt, Some(current));
    assert_eq!(last_sequence, 1);
    assert!(!append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(current),
            attempt: earlier,
            sequence: 5,
            delta: "stale output",
        },
    ));
    assert_eq!(text, "new attempt");
    assert!(!append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: false,
            active_attempt: None,
            attempt: current,
            sequence: 2,
            delta: "wrong run",
        },
    ));
    assert_eq!(text, "new attempt");
}

#[test]
fn activity_attempt_change_resets_sequence_before_new_stream_output() {
    let earlier = AttemptId::FIRST;
    let current = earlier.next().unwrap();
    let mut text = "superseded output".to_owned();
    let mut displayed_attempt = Some(earlier);
    let mut last_sequence = 4;

    apply_activity_attempt_change(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        current,
    );
    assert_eq!(text, "");
    assert_eq!(displayed_attempt, Some(current));
    assert_eq!(last_sequence, 0);
    assert!(append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(current),
            attempt: current,
            sequence: 1,
            delta: "current output",
        },
    ));
    assert_eq!(text, "current output");
    assert_eq!(last_sequence, 1);
}

#[test]
fn provisional_output_accepts_restarted_sequence_within_same_attempt() {
    let attempt = AttemptId::FIRST;

    let mut text = "first call".to_owned();
    let mut displayed_attempt = Some(attempt);
    let mut last_sequence = 3;
    assert!(append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(attempt),
            attempt,
            sequence: 1,
            delta: " then second call",
        },
    ));
    assert_eq!(text, "first call then second call");
    assert_eq!(last_sequence, 1);
    assert!(append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(attempt),
            attempt,
            sequence: 2,
            delta: " plus another delta",
        },
    ));
    assert_eq!(text, "first call then second call plus another delta");
    assert_eq!(last_sequence, 2);
}
