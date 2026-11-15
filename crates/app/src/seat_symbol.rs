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
    use uuid::Uuid;

    /// A seat whose random low 64 bits are `low`; the high bits (a UUIDv7 timestamp) are arbitrary.
    fn seat_with_low_bits(high: u64, low: u64) -> SeatId {
        SeatId::from_uuid(Uuid::from_u128((u128::from(high) << 64) | u128::from(low)))
    }

    #[test]
    fn symbol_and_tone_come_from_the_low_bits_by_a_fixed_rule() {
        // index = low % 64, tone = (low / 64) % 5; the timestamp half never matters.
        assert_eq!(
            seat_symbol(seat_with_low_bits(7, 0)),
            ("seat/code-xml.svg".to_owned(), 0)
        );
        assert_eq!(
            seat_symbol(seat_with_low_bits(7, 1)),
            ("seat/terminal.svg".to_owned(), 0)
        );
        assert_eq!(
            seat_symbol(seat_with_low_bits(7, 64 + 2)),
            ("seat/braces.svg".to_owned(), 1)
        );
        assert_eq!(
            seat_symbol(seat_with_low_bits(7, 4 * 64 + 63)),
            ("seat/zap.svg".to_owned(), 4)
        );
        assert_eq!(
            seat_symbol(seat_with_low_bits(99, 1)),
            seat_symbol(seat_with_low_bits(7, 1))
        );
    }

    #[test]
    fn two_seats_can_collide_and_a_seat_never_changes() {
        // 5 * 64 wraps the tone back to 0, so this seat shares both with low bits 0.
        let first = seat_with_low_bits(1, 0);
        let colliding = seat_with_low_bits(2, 5 * 64);
        assert_eq!(seat_symbol(first), seat_symbol(colliding));
        assert_eq!(seat_symbol(first), seat_symbol(first));
    }

    #[test]
    fn a_symbol_depends_only_on_the_seat_id_so_it_survives_removal_reopen_and_other_seats() {
        let id = seat_with_low_bits(5, 123);
        let alone = seat_symbol(id);
        // Nothing else is an input: not the other seats, their order, how many are loaded or archived.
        assert_eq!(seat_symbol(id), alone);
        assert_eq!(
            seat_symbol(seat_with_low_bits(5, 123)),
            alone,
            "reopened ids map the same way"
        );
        assert_eq!(
            seat_symbol(seat_with_low_bits(u64::MAX, 123)),
            alone,
            "the timestamp half never matters"
        );
    }

    #[test]
    fn more_than_sixty_four_seats_reuse_symbols_and_colliding_seats_still_differ_by_name() {
        let symbols: std::collections::HashSet<_> = (0..65)
            .map(|low| seat_symbol(seat_with_low_bits(1, low)).0)
            .collect();
        assert_eq!(
            symbols.len(),
            64,
            "65 seats cannot all differ: one symbol repeats"
        );
        assert_eq!(
            seat_symbol(seat_with_low_bits(1, 0)),
            seat_symbol(seat_with_low_bits(2, 5 * 64))
        );
    }

    #[test]
    fn every_symbol_is_an_svg_and_a_tone_index_picks_its_theme_hue() {
        assert!(
            SEAT_SYMBOLS
                .iter()
                .all(|(_, svg)| svg.starts_with(b"<!--") || svg.starts_with(b"<svg"))
        );
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        for (tone, hue) in theme.seat_tones.iter().enumerate() {
            assert_eq!(seat_tone(&theme, tone), *hue);
        }
        assert_eq!(
            seat_tone(&theme, 5),
            theme.text,
            "an out-of-range tone falls back to text"
        );
    }
}
