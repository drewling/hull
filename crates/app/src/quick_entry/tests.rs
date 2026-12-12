use super::{Selection, message_text};

#[test]
fn the_lead_sees_every_selected_line_quoted_above_the_request() {
    let selection = Selection::new(Some("Mail"), "  Invoice 0423 is overdue.\nThanks, Dana\n");
    assert_eq!(selection.label, "Selected text from Mail");
    assert_eq!(
        message_text(&[selection], "Draft a reply"),
        "Selected text from Mail:\n\n> Invoice 0423 is overdue.\n> Thanks, Dana\n\nDraft a reply"
    );
    assert_eq!(message_text(&[], "Check the ledger"), "Check the ledger");
}

#[test]
fn every_selection_stays_quoted_once_above_the_request() {
    let first = Selection::new(Some("Mail"), "Invoice 0423");
    let second = Selection::new(None, "Net 30");
    assert_eq!(
        message_text(&[first, second], "Reply"),
        "Selected text from Mail:\n\n> Invoice 0423\n\nSelected text:\n\n> Net 30\n\nReply"
    );
}
