use super::*;
use crate::view_model::{CaptureState, fixture_snapshot};

#[test]
fn empty_palette_surfaces_running_seats_and_selected_seat_actions() {
    let snapshot = fixture_snapshot(CaptureState::Populated);
    let selected_id = snapshot.seats[0].seat;

    let items = app_palette_results(&snapshot, None);
    let visible = visible_results(&items, "", std::slice::from_ref(&selected_id));
    assert!(visible.iter().any(|item| {
        item.id == PaletteResultId::Seat(selected_id)
            && item.group == "Seats"
            && item.shortcut.as_deref() == Some("secondary-alt-1")
    }));

    let selected = app_palette_results(&snapshot, Some(selected_id));
    let open = selected
        .iter()
        .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat))
        .expect("Open selected seat stays discoverable");
    assert_eq!(open.availability, Availability::Available);
    assert_eq!(open.detail, snapshot.seats[0].display_name);
    assert_eq!(
        visible_results(&selected, "", &[])[0].id,
        PaletteResultId::Command(PaletteCommandId::OpenTerminal),
        "an open seat's palette leads with its Terminal"
    );
}

#[test]
fn hull_chat_actions_remain_available_without_a_project() {
    let items = app_palette_results(&fixture_snapshot(CaptureState::NoProject), None);
    let availability = |id| {
        items
            .iter()
            .find(|item| item.id == PaletteResultId::Command(id))
            .expect("palette command")
            .availability
            .clone()
    };
    assert_eq!(
        availability(PaletteCommandId::FindInChat),
        Availability::Available
    );
    assert_eq!(
        availability(PaletteCommandId::StopWork),
        Availability::Available
    );
    assert_eq!(
        availability(PaletteCommandId::OpenRoutines),
        Availability::Unavailable(NO_PROJECT_REASON.to_owned())
    );
}
