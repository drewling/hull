//! Curated Lucide symbols a seat shows beside its name, and the stable pick of one per seat.
//!
//! The set and its five tones come from the FigCraft file (section 6, "Seat icon index"); Lucide is ISC licensed.
//! The symbol can be chosen by the creating agent; the tone and fallback symbol are stable per seat.

use gpui::Rgba;
use hull_core::SeatId;

use crate::theme::Theme;

/// Symbols grouped by the kind of work a seat does; the group is only for reading this list.
pub(crate) const SEAT_SYMBOL_SVGS: [&[u8]; 64] = [
    // Build
    include_bytes!("../assets/seat/code-xml.svg"),
    include_bytes!("../assets/seat/terminal.svg"),
    include_bytes!("../assets/seat/braces.svg"),
    include_bytes!("../assets/seat/binary.svg"),
    include_bytes!("../assets/seat/hammer.svg"),
    include_bytes!("../assets/seat/wrench.svg"),
    include_bytes!("../assets/seat/package.svg"),
    include_bytes!("../assets/seat/workflow.svg"),
    // Review
    include_bytes!("../assets/seat/eye.svg"),
    include_bytes!("../assets/seat/scan-eye.svg"),
    include_bytes!("../assets/seat/search.svg"),
    include_bytes!("../assets/seat/scan-search.svg"),
    include_bytes!("../assets/seat/git-compare.svg"),
    include_bytes!("../assets/seat/git-pull-request.svg"),
    include_bytes!("../assets/seat/shield-check.svg"),
    include_bytes!("../assets/seat/bug.svg"),
    // Research
    include_bytes!("../assets/seat/telescope.svg"),
    include_bytes!("../assets/seat/compass.svg"),
    include_bytes!("../assets/seat/microscope.svg"),
    include_bytes!("../assets/seat/flask-conical.svg"),
    include_bytes!("../assets/seat/book-open.svg"),
    include_bytes!("../assets/seat/library.svg"),
    include_bytes!("../assets/seat/file-search.svg"),
    include_bytes!("../assets/seat/lightbulb.svg"),
    // Design
    include_bytes!("../assets/seat/palette.svg"),
    include_bytes!("../assets/seat/paintbrush.svg"),
    include_bytes!("../assets/seat/pen-tool.svg"),
    include_bytes!("../assets/seat/pencil.svg"),
    include_bytes!("../assets/seat/ruler.svg"),
    include_bytes!("../assets/seat/layout-dashboard.svg"),
    include_bytes!("../assets/seat/monitor.svg"),
    include_bytes!("../assets/seat/accessibility.svg"),
    // Plan
    include_bytes!("../assets/seat/target.svg"),
    include_bytes!("../assets/seat/flag.svg"),
    include_bytes!("../assets/seat/clipboard-list.svg"),
    include_bytes!("../assets/seat/list-checks.svg"),
    include_bytes!("../assets/seat/list-todo.svg"),
    include_bytes!("../assets/seat/calendar-clock.svg"),
    include_bytes!("../assets/seat/route.svg"),
    include_bytes!("../assets/seat/git-branch.svg"),
    // Data
    include_bytes!("../assets/seat/database.svg"),
    include_bytes!("../assets/seat/server.svg"),
    include_bytes!("../assets/seat/cloud.svg"),
    include_bytes!("../assets/seat/network.svg"),
    include_bytes!("../assets/seat/chart-column.svg"),
    include_bytes!("../assets/seat/chart-pie.svg"),
    include_bytes!("../assets/seat/chart-no-axes-combined.svg"),
    include_bytes!("../assets/seat/files.svg"),
    // Coordinate
    include_bytes!("../assets/seat/users.svg"),
    include_bytes!("../assets/seat/user-round.svg"),
    include_bytes!("../assets/seat/bot.svg"),
    include_bytes!("../assets/seat/brain-circuit.svg"),
    include_bytes!("../assets/seat/messages-square.svg"),
    include_bytes!("../assets/seat/message-circle.svg"),
    include_bytes!("../assets/seat/inbox.svg"),
    include_bytes!("../assets/seat/send.svg"),
    // Operate
    include_bytes!("../assets/seat/settings.svg"),
    include_bytes!("../assets/seat/cog.svg"),
    include_bytes!("../assets/seat/shield.svg"),
    include_bytes!("../assets/seat/lock-keyhole.svg"),
    include_bytes!("../assets/seat/key-round.svg"),
    include_bytes!("../assets/seat/timer.svg"),
    include_bytes!("../assets/seat/bell.svg"),
    include_bytes!("../assets/seat/zap.svg"),
];

const TONE_COUNT: u64 = 5;

/// The asset path and tone index for a seat. UUIDv7 ids start with a timestamp, so only the random low
/// bits are used; seats created in the same second still spread across the set.
pub(crate) fn seat_symbol(seat: SeatId) -> (String, usize) {
    let random = (seat.as_uuid().as_u128() & u128::from(u64::MAX)) as u64;
    let index = (random % SEAT_SYMBOL_SVGS.len() as u64) as usize;
    let tone = (random / SEAT_SYMBOL_SVGS.len() as u64 % TONE_COUNT) as usize;
    let name = hull_core::SEAT_ICON_NAMES
        .get(index)
        .copied()
        .unwrap_or("code-xml");
    (format!("seat/{name}.svg"), tone)
}

pub(crate) fn seat_icon(seat: SeatId, icon: Option<&str>) -> (String, usize) {
    let (fallback, tone) = seat_symbol(seat);
    let path = icon
        .filter(|icon| hull_core::SEAT_ICON_NAMES.contains(icon))
        .map_or(fallback, |icon| format!("seat/{icon}.svg"));
    (path, tone)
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
    fn chosen_icon_keeps_the_seats_tone_and_missing_icons_fall_back() {
        let seat = seat_with_low_bits(7, 66);
        let fallback = seat_symbol(seat);
        assert_eq!(
            seat_icon(seat, Some("terminal")),
            ("seat/terminal.svg".into(), fallback.1)
        );
        assert_eq!(seat_icon(seat, None), fallback);
        assert_eq!(seat_icon(seat, Some("unknown")), fallback);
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
            SEAT_SYMBOL_SVGS
                .iter()
                .all(|svg| svg.starts_with(b"<!--") || svg.starts_with(b"<svg"))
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
