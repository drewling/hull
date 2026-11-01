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
    




}
