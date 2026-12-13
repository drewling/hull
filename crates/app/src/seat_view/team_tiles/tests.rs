use super::{Placed, Span, place};
use hull_core::SeatId;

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

fn placed(column: usize, row: usize, span: Span) -> Placed {
    Placed {
        index: 0,
        seat: SeatId::new(),
        column,
        row,
        span,
    }
}

#[test]
fn seams_only_cover_adjoining_cells() {
    let tall = placed(0, 0, Span::COLUMN);
    let right_top = placed(1, 0, Span::CELL);
    let below_right = placed(1, 1, Span::CELL);
    let layout = [tall, right_top, below_right];
    assert!(tall.has_right_neighbour(&layout, 0));
    assert!(tall.has_right_neighbour(&layout, 1));
    assert!(right_top.has_bottom_neighbour(&layout, 1));

    let right_top_only = [tall, right_top];
    assert!(tall.has_right_neighbour(&right_top_only, 0));
    assert!(!tall.has_right_neighbour(&right_top_only, 1));
    assert!(!right_top.has_bottom_neighbour(&right_top_only, 1));

    let wide = placed(0, 0, Span::clamped(2, 1));
    let below_left = placed(0, 1, Span::CELL);
    let bottom_partial = [wide, below_left];
    assert!(wide.has_bottom_neighbour(&bottom_partial, 0));
    assert!(!wide.has_bottom_neighbour(&bottom_partial, 1));
}
