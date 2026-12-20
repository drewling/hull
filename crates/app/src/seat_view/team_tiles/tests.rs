use super::{Span, place, tile_handles_working_directory_change};
use hull_core::{ProjectId, SeatId};

fn cells(count: usize) -> Vec<Span> {
    vec![Span::CELL; count]
}

#[test]
fn a_lead_column_then_single_cells_fill_two_rows_per_column() {
    let spans = [[Span::COLUMN].as_slice(), &cells(3)].concat();
    assert_eq!(place(&spans), [(0, 0), (1, 0), (1, 1), (2, 0)]);
}

#[test]
fn a_wide_tile_pushes_later_tiles_along_and_a_gap_is_filled_by_what_fits() {
    // A 2x1 tile in the top row leaves the cells below it for the next two seats.
    let spans = [Span::clamped(2, 1), Span::CELL, Span::CELL, Span::CELL];
    assert_eq!(place(&spans), [(0, 0), (0, 1), (1, 1), (2, 0)]);
}

#[test]
fn shapes_one_by_two_two_by_two_and_three_by_two_take_whole_columns() {
    let spans = [
        Span::COLUMN,
        Span::clamped(2, 2),
        Span::clamped(3, 2),
        Span::CELL,
    ];
    assert_eq!(place(&spans), [(0, 0), (1, 0), (3, 0), (6, 0)]);
}

#[test]
fn only_the_non_shared_tile_for_a_working_directory_change_invalidates() {
    let project = ProjectId::new();
    let shared = SeatId::new();
    let other = SeatId::new();

    assert!(tile_handles_working_directory_change(
        project, None, project, other
    ));
    assert!(!tile_handles_working_directory_change(
        project,
        Some(shared),
        project,
        shared,
    ));
    assert!(!tile_handles_working_directory_change(
        project,
        None,
        ProjectId::new(),
        other,
    ));
}
