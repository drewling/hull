//! Curated Lucide symbols a seat shows beside its name, and the stable pick of one per seat.
//!
//! The set and its five tones come from the FigCraft file (section 6, "Seat icon index"); Lucide is ISC licensed.
//! A seat's symbol and tone are derived from its id, so they never change and need no stored state or control.

use gpui::Rgba;
use hull_core::SeatId;

use crate::theme::Theme;

/// Symbols grouped by the kind of work a seat does; the group is only for reading this list.
pub(crate) const SEAT_SYMBOLS: [(&str, &[u8]); 64] = [
    // Build
    ("code-xml", include_bytes!("../assets/seat/code-xml.svg")),
    ("terminal", include_bytes!("../assets/seat/terminal.svg")),
    ("braces", include_bytes!("../assets/seat/braces.svg")),
    ("binary", include_bytes!("../assets/seat/binary.svg")),
    ("hammer", include_bytes!("../assets/seat/hammer.svg")),
    ("wrench", include_bytes!("../assets/seat/wrench.svg")),
    ("package", include_bytes!("../assets/seat/package.svg")),
    ("workflow", include_bytes!("../assets/seat/workflow.svg")),
    // Review
    ("eye", include_bytes!("../assets/seat/eye.svg")),
    ("scan-eye", include_bytes!("../assets/seat/scan-eye.svg")),
    ("search", include_bytes!("../assets/seat/search.svg")),
    (
        "scan-search",
        include_bytes!("../assets/seat/scan-search.svg"),
    ),
    (
        "git-compare",
        include_bytes!("../assets/seat/git-compare.svg"),
    ),
    (
        "git-pull-request",
        include_bytes!("../assets/seat/git-pull-request.svg"),
    ),
    (
        "shield-check",
        include_bytes!("../assets/seat/shield-check.svg"),
    ),
    ("bug", include_bytes!("../assets/seat/bug.svg")),
    // Research
    ("telescope", include_bytes!("../assets/seat/telescope.svg")),
    ("compass", include_bytes!("../assets/seat/compass.svg")),
    (
        "microscope",
        include_bytes!("../assets/seat/microscope.svg"),
    ),
    (
        "flask-conical",
        include_bytes!("../assets/seat/flask-conical.svg"),
    ),
    ("book-open", include_bytes!("../assets/seat/book-open.svg")),
    ("library", include_bytes!("../assets/seat/library.svg")),
    (
        "file-search",
        include_bytes!("../assets/seat/file-search.svg"),
    ),
    ("lightbulb", include_bytes!("../assets/seat/lightbulb.svg")),
    // Design
    ("palette", include_bytes!("../assets/seat/palette.svg")),
    (
        "paintbrush",
        include_bytes!("../assets/seat/paintbrush.svg"),
    ),
    ("pen-tool", include_bytes!("../assets/seat/pen-tool.svg")),
    ("pencil", include_bytes!("../assets/seat/pencil.svg")),
    ("ruler", include_bytes!("../assets/seat/ruler.svg")),
    (
        "layout-dashboard",
        include_bytes!("../assets/seat/layout-dashboard.svg"),
    ),
    ("monitor", include_bytes!("../assets/seat/monitor.svg")),
    (
        "accessibility",
        include_bytes!("../assets/seat/accessibility.svg"),
    ),
    // Plan
    ("target", include_bytes!("../assets/seat/target.svg")),
    ("flag", include_bytes!("../assets/seat/flag.svg")),
    (
        "clipboard-list",
        include_bytes!("../assets/seat/clipboard-list.svg"),
    ),
    (
        "list-checks",
        include_bytes!("../assets/seat/list-checks.svg"),
    ),
    ("list-todo", include_bytes!("../assets/seat/list-todo.svg")),
    (
        "calendar-clock",
        include_bytes!("../assets/seat/calendar-clock.svg"),
    ),
    ("route", include_bytes!("../assets/seat/route.svg")),
    (
        "git-branch",
        include_bytes!("../assets/seat/git-branch.svg"),
    ),
    // Data
    ("database", include_bytes!("../assets/seat/database.svg")),
    ("server", include_bytes!("../assets/seat/server.svg")),
    ("cloud", include_bytes!("../assets/seat/cloud.svg")),
    ("network", include_bytes!("../assets/seat/network.svg")),
    (
        "chart-column",
        include_bytes!("../assets/seat/chart-column.svg"),
    ),
    ("chart-pie", include_bytes!("../assets/seat/chart-pie.svg")),
    (
        "chart-no-axes-combined",
        include_bytes!("../assets/seat/chart-no-axes-combined.svg"),
    ),
    ("files", include_bytes!("../assets/seat/files.svg")),
    // Coordinate
    ("users", include_bytes!("../assets/seat/users.svg")),
    (
        "user-round",
        include_bytes!("../assets/seat/user-round.svg"),
    ),
    ("bot", include_bytes!("../assets/seat/bot.svg")),
    (
        "brain-circuit",
        include_bytes!("../assets/seat/brain-circuit.svg"),
    ),
    (
        "messages-square",
        include_bytes!("../assets/seat/messages-square.svg"),
    ),
    (
        "message-circle",
        include_bytes!("../assets/seat/message-circle.svg"),
    ),
    ("inbox", include_bytes!("../assets/seat/inbox.svg")),
    ("send", include_bytes!("../assets/seat/send.svg")),
    // Operate
    ("settings", include_bytes!("../assets/seat/settings.svg")),
    ("cog", include_bytes!("../assets/seat/cog.svg")),
    ("shield", include_bytes!("../assets/seat/shield.svg")),
    (
        "lock-keyhole",
        include_bytes!("../assets/seat/lock-keyhole.svg"),
    ),
    ("key-round", include_bytes!("../assets/seat/key-round.svg")),
    ("timer", include_bytes!("../assets/seat/timer.svg")),
    ("bell", include_bytes!("../assets/seat/bell.svg")),
    ("zap", include_bytes!("../assets/seat/zap.svg")),
];

const TONE_COUNT: u64 = 5;

/// The asset path and tone index for a seat. UUIDv7 ids start with a timestamp, so only the random low
/// bits are used; seats created in the same second still spread across the set.
pub(crate) fn seat_symbol(seat: SeatId) -> (String, usize) {
    let random = (seat.as_uuid().as_u128() & u128::from(u64::MAX)) as u64;
    let index = (random % SEAT_SYMBOLS.len() as u64) as usize;
    let tone = (random / SEAT_SYMBOLS.len() as u64 % TONE_COUNT) as usize;
    let name = SEAT_SYMBOLS.get(index).map_or("code-xml", |(name, _)| name);
    (format!("seat/{name}.svg"), tone)
}

pub(crate) fn seat_tone(theme: &Theme, tone: usize) -> Rgba {
    theme.seat_tones.get(tone).copied().unwrap_or(theme.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seat_keeps_one_symbol_and_new_seats_spread_across_the_set() {
        let seat = SeatId::new();
        assert_eq!(seat_symbol(seat), seat_symbol(seat));
        let symbols: std::collections::HashSet<_> =
            (0..64).map(|_| seat_symbol(SeatId::new()).0).collect();
        assert!(
            symbols.len() > 30,
            "only {} distinct symbols for 64 seats",
            symbols.len()
        );
    }
}
