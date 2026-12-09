use super::{Selection, message_text};

#[test]
fn the_lead_sees_every_selected_line_quoted_above_the_request() {
    let selection = Selection::new(Some("Mail"), "  Invoice 0423 is overdue.\nThanks, Dana\n");
    assert_eq!(selection.label, "Selected text from Mail");
    assert_eq!(
        message_text(Some(&selection), "Draft a reply"),
        "Selected text from Mail:\n\n> Invoice 0423 is overdue.\n> Thanks, Dana\n\nDraft a reply"
    );
    assert_eq!(message_text(None, "Check the ledger"), "Check the ledger");
}
