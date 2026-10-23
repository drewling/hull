//! Seat sidebar structure as plain data. No GPUI view calls live here.
//!
//! The rows and metrics are toolkit independent so the T2 port can hand them
//! straight to gpui-component's `Sidebar`, `SidebarGroup` and `SidebarMenuItem`.
//!
//! Learned from (read only, nothing copied):
//! - gpui-component `crates/component/src/sidebar/{mod,group,menu}.rs`: 255 px
//!   default width, 48 px icon rail, 12 px outer inset, 28 px item height,
//!   32 px group label in the extra small size at 70 percent foreground.
//! - Zed `crates/sidebar/src/sidebar.rs` and `crates/ui/src/components/list/list_item.rs`:
//!   200 px minimum width, 12 px indent step, every row label truncates.

// Staged ahead of the T2 view wiring. Remove this allow once shell.rs renders
// from `sidebar_rows`.
#![allow(dead_code)]

use crate::fixtures::{AppSeat, AppSeatStatus};

/// Expanded width. Close to gpui-component's 255 px, on our 4 px grid.
pub const WIDTH: f32 = 248.0;
/// Narrowest width the drag handle allows, matching Zed's thread list.
pub const MIN_WIDTH: f32 = 200.0;
/// Widest width the drag handle allows.
pub const MAX_WIDTH: f32 = 400.0;
/// Status rail width when collapsed. Same as gpui-component's icon rail.
pub const RAIL_WIDTH: f32 = 48.0;

/// Seat rows and group labels share one 32 px rhythm so keyboard paging
/// moves by whole rows. Zed's sidebar thread rows are 24 px of content plus
/// 4 px above and below, and its project headers are one tab height.
pub const ROW_HEIGHT: f32 = 32.0;
pub const GROUP_HEIGHT: f32 = 32.0;

/// Rows run edge to edge like Zed's sidebar. The selected fill spans the full
/// width and the text sits 12 px in, level with the group labels.
pub const LIST_INSET_X: f32 = 0.0;
pub const ROW_PAD_X: f32 = 12.0;
pub const GROUP_PAD_X: f32 = 12.0;
/// Space above a group label so pods read as separate blocks.
pub const GROUP_GAP_TOP: f32 = 8.0;
/// Rail buttons are square, centered in the 48 px rail.
pub const RAIL_BUTTON: f32 = 32.0;
pub const STATUS_SLOT: f32 = 16.0;
pub const STATUS_GAP: f32 = 6.0;
pub const TRAILING_GAP: f32 = 8.0;
/// Fits "59m", "23h" and "12d" in tabular figures at 12 px.
pub const AGE_COLUMN: f32 = 40.0;
pub const RAIL_RADIUS: f32 = 6.0;

#[derive(Clone, Debug, PartialEq)]
pub enum SidebarRow {
    Group {
        name: String,
        count: usize,
    },
    Seat {
        /// Index into the snapshot's seat list, kept for selection.
        seat_index: usize,
        name: String,
        status: AppSeatStatus,
        /// Short word after the name. `None` keeps quiet states quiet.
        status_word: Option<&'static str>,
        held: Option<u64>,
        age: String,
    },
}

impl SidebarRow {
    pub fn height(&self) -> f32 {
        match self {
            Self::Group { .. } => GROUP_HEIGHT,
            Self::Seat { .. } => ROW_HEIGHT,
        }
    }

    pub fn group_label(name: &str, count: usize) -> String {
        format!("{name} · {count}")
    }
}

/// Words shown in the row. Running and Idle stay silent because the mark
/// already says it. Unknown gets a word per the U4 brief, so an unknown seat
/// never looks like a calm idle one.
pub fn status_word(status: AppSeatStatus) -> Option<&'static str> {
    match status {
        AppSeatStatus::Running | AppSeatStatus::Idle => None,
        AppSeatStatus::Waiting
        | AppSeatStatus::Failed
        | AppSeatStatus::Stale
        | AppSeatStatus::Human
        | AppSeatStatus::Unknown => Some(status.label()),
    }
}

/// Pods sorted by name, then an "Ungrouped" group last. Empty groups are
/// skipped. Seat order inside a group follows the snapshot.
pub fn sidebar_rows(seats: &[AppSeat]) -> Vec<SidebarRow> {
    let pods = seats
        .iter()
        .filter_map(|seat| seat.pod.as_deref())
        .collect::<std::collections::BTreeSet<_>>();
    let mut rows = Vec::with_capacity(seats.len() + pods.len() + 1);
    for pod in pods.into_iter().map(Some).chain([None]) {
        let members = seats
            .iter()
            .enumerate()
            .filter(|(_, seat)| seat.pod.as_deref() == pod)
            .collect::<Vec<_>>();
        if members.is_empty() {
            continue;
        }
        rows.push(SidebarRow::Group {
            name: pod.unwrap_or("Ungrouped").to_owned(),
            count: members.len(),
        });
        rows.extend(
            members
                .into_iter()
                .map(|(seat_index, seat)| SidebarRow::Seat {
                    seat_index,
                    name: seat.name.clone(),
                    status: seat.status,
                    status_word: status_word(seat.status),
                    held: seat.held.filter(|count| *count > 0),
                    age: seat.age.clone(),
                }),
        );
    }
    rows
}

/// Width left for the seat name at a given sidebar width, before any status
/// word or held count. The name cell must get this as a shrinkable flex cell
/// with min width 0 and a truncating label, so long names end in an ellipsis
/// instead of clipping ("provider-smoke-20" bug on main).
pub fn name_budget(sidebar_width: f32) -> f32 {
    sidebar_width
        - 2.0 * LIST_INSET_X
        - 2.0 * ROW_PAD_X
        - STATUS_SLOT
        - STATUS_GAP
        - TRAILING_GAP
        - AGE_COLUMN
}

/// Width the trailing status word and held count take before the age column,
/// each with its 8 px gap. Estimated at 7 px per character of 12 px system
/// text, which errs wide so the name ellipsizes before it can collide.
pub fn suffix_width(status_word: Option<&str>, held: Option<u64>) -> f32 {
    let chars = |text: &str| {
        let count = u16::try_from(text.chars().count()).unwrap_or(u16::MAX);
        f32::from(count) * 7.0 + TRAILING_GAP
    };
    status_word.map_or(0.0, chars) + held.map_or(0.0, |held| chars(&format!("{held} held")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat(name: &str, pod: Option<&str>, status: AppSeatStatus) -> AppSeat {
        AppSeat {
            id: name.to_owned(),
            name: name.to_owned(),
            current_task: None,
            pod: pod.map(str::to_owned),
            status,
            age: "3m".to_owned(),
            activity_detail: String::new(),
            held: None,
        }
    }

    #[test]
    fn pods_sort_by_name_and_ungrouped_comes_last() {
        let seats = [
            seat("qa", Some("core"), AppSeatStatus::Idle),
            seat("solo", None, AppSeatStatus::Running),
            seat("lead", Some("main"), AppSeatStatus::Waiting),
            seat("impl", Some("core"), AppSeatStatus::Running),
        ];
        let rows = sidebar_rows(&seats);
        let shape = rows
            .iter()
            .map(|row| match row {
                SidebarRow::Group { name, count } => SidebarRow::group_label(name, *count),
                SidebarRow::Seat {
                    seat_index, name, ..
                } => format!("{seat_index}:{name}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            shape,
            [
                "core · 2",
                "0:qa",
                "3:impl",
                "main · 1",
                "2:lead",
                "Ungrouped · 1",
                "1:solo"
            ]
        );
    }

    #[test]
    fn quiet_states_have_no_word_and_unknown_is_never_silent() {
        assert_eq!(status_word(AppSeatStatus::Running), None);
        assert_eq!(status_word(AppSeatStatus::Idle), None);
        assert_eq!(status_word(AppSeatStatus::Unknown), Some("Unknown"));
        assert_eq!(status_word(AppSeatStatus::Human), Some("You"));
    }

    #[test]
    fn zero_held_is_hidden() {
        let mut held = seat("a", None, AppSeatStatus::Idle);
        held.held = Some(0);
        let rows = sidebar_rows(&[held]);
        assert!(matches!(rows[1], SidebarRow::Seat { held: None, .. }));
    }

    #[test]
    fn rows_share_one_rhythm_and_edges_match_twelve_px() {
        assert!((ROW_HEIGHT - GROUP_HEIGHT).abs() < f32::EPSILON);
        assert!((LIST_INSET_X + ROW_PAD_X - GROUP_PAD_X).abs() < f32::EPSILON);
        assert!((MIN_WIDTH..=MAX_WIDTH).contains(&WIDTH));
    }

    #[test]
    fn suffix_reserves_room_for_words_and_held_counts() {
        assert!(suffix_width(None, None).abs() < f32::EPSILON);
        assert!((suffix_width(Some("Stale"), None) - 43.0).abs() < f32::EPSILON);
        assert!(suffix_width(Some("Waiting"), Some(2)) > suffix_width(Some("Waiting"), None));
        // A waiting seat with held work still keeps a usable name cell.
        assert!(name_budget(WIDTH) - suffix_width(Some("Waiting"), Some(2)) > 40.0);
    }

    #[test]
    fn name_keeps_a_usable_budget_at_minimum_width() {
        // About 15 characters of 13 px system UI text at the narrowest width.
        assert!(name_budget(MIN_WIDTH) >= 104.0);
        assert!((name_budget(WIDTH) - 154.0).abs() < f32::EPSILON);
    }
}
