//! Keyboard stepping through a flat list, shared by every list screen.

/// Move a list selection by `delta` rows, stopping at either end.
///
/// With nothing selected, a forward step lands on the first row and a backward
/// step on the last, so Up and Down always pick something visible. Returns
/// `None` only for an empty list.
pub(crate) fn step_clamped(current: Option<usize>, len: usize, delta: isize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match current {
        Some(index) => index.min(last).saturating_add_signed(delta).min(last),
        None if delta < 0 => last,
        None => 0,
    })
}

/// Move a list selection one row, wrapping past either end.
pub(crate) fn step_wrapping(current: Option<usize>, len: usize, forward: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match (current.map(|index| index.min(last)), forward) {
        (None, true) => 0,
        (None | Some(0), false) => last,
        (Some(index), true) if index == last => 0,
        (Some(index), true) => index + 1,
        (Some(index), false) => index - 1,
    })
}

#[cfg(test)]
mod tests {
    use super::{step_clamped, step_wrapping};

    #[test]
    fn clamped_steps_stop_at_the_ends_and_start_from_the_step_direction() {
        assert_eq!(step_clamped(None, 0, 1), None);
        assert_eq!(step_clamped(None, 3, 1), Some(0));
        assert_eq!(step_clamped(None, 3, -1), Some(2));
        assert_eq!(step_clamped(Some(0), 3, -1), Some(0));
        assert_eq!(step_clamped(Some(2), 3, 1), Some(2));
        assert_eq!(step_clamped(Some(1), 10, 5), Some(6));
        assert_eq!(step_clamped(Some(1), 10, isize::MAX), Some(9));
        // A stale index from a list that just shrank still lands on a real row.
        assert_eq!(step_clamped(Some(7), 3, -1), Some(1));
    }

    #[test]
    fn wrapping_steps_cycle_past_both_ends() {
        assert_eq!(step_wrapping(Some(0), 0, true), None);
        assert_eq!(step_wrapping(None, 3, true), Some(0));
        assert_eq!(step_wrapping(None, 3, false), Some(2));
        assert_eq!(step_wrapping(Some(2), 3, true), Some(0));
        assert_eq!(step_wrapping(Some(0), 3, false), Some(2));
        assert_eq!(step_wrapping(Some(9), 3, true), Some(0));
    }
}
