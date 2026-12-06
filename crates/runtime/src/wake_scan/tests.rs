use super::*;

#[test]
fn default_wake_backoff_is_bounded_and_stops_after_eight_failures() {
    let now = Timestamp::from_utc(jiff::Timestamp::new(1_800_000_000, 0).unwrap()).unwrap();
    let expected_seconds = [5, 10, 20, 40, 80, 160, 300];
    for (attempt, seconds) in (1_u32..=7).zip(expected_seconds) {
        assert_eq!(
            decide_wake_retry(now, attempt, true),
            Some(
                Timestamp::from_utc(
                    now.as_utc()
                        .checked_add(SignedDuration::from_secs(seconds))
                        .unwrap()
                )
                .unwrap()
            )
        );
    }
    assert_eq!(decide_wake_retry(now, 8, true), None);
    assert_eq!(decide_wake_retry(now, 1, false), None);
}
