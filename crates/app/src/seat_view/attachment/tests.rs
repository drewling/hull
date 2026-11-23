use super::{AttachmentError, PendingAttachment, message_with_attachment, read_text_file};

#[test]
fn text_attachments_accept_utf8_txt_and_md_up_to_the_limit() {
    let directory = tempfile::tempdir().unwrap();
    let markdown = directory.path().join("notes.MD");
    std::fs::write(&markdown, "# notes\nhello").unwrap();

    let attachment = read_text_file(&markdown).unwrap();
    assert_eq!(attachment.display_name, "notes.MD");
    assert_eq!(attachment.contents, "# notes\nhello");

    let text = directory.path().join("limit.txt");
    std::fs::write(&text, vec![b'a'; 64 * 1024]).unwrap();
    assert_eq!(read_text_file(&text).unwrap().contents.len(), 64 * 1024);
}

#[test]
fn text_attachments_reject_unsupported_large_non_utf8_and_non_files() {
    let directory = tempfile::tempdir().unwrap();
    let unsupported = directory.path().join("image.png");
    std::fs::write(&unsupported, b"not an image").unwrap();
    assert_eq!(
        read_text_file(&unsupported),
        Err(AttachmentError::UnsupportedExtension)
    );

    let oversized = directory.path().join("large.txt");
    std::fs::write(&oversized, vec![b'a'; 64 * 1024 + 1]).unwrap();
    assert_eq!(read_text_file(&oversized), Err(AttachmentError::TooLarge));

    let invalid = directory.path().join("invalid.md");
    std::fs::write(&invalid, [0xff, 0xfe]).unwrap();
    assert_eq!(
        read_text_file(&invalid),
        Err(AttachmentError::InvalidEncoding)
    );

    let non_file = directory.path().join("folder.txt");
    std::fs::create_dir(&non_file).unwrap();
    assert_eq!(read_text_file(&non_file), Err(AttachmentError::ReadFailed));
}

#[test]
fn attachment_display_name_drops_control_and_bidi_characters() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes\u{202e}.txt");
    std::fs::write(&path, "contents").unwrap();

    let attachment = read_text_file(&path).unwrap();
    assert_eq!(attachment.display_name, "notes.txt");
}

#[test]
fn sending_an_attachment_keeps_its_full_text_and_safe_name() {
    let attachment = PendingAttachment {
        display_name: "notes.md".to_owned(),
        contents: "first line\nsecond line\n".to_owned(),
    };

    assert_eq!(
        message_with_attachment("Review this", Some(&attachment)),
        "Attached text file: notes.md\n\nfirst line\nsecond line\n\n\nUser message:\nReview this"
    );
    assert_eq!(
        message_with_attachment("  ", Some(&attachment)),
        "Attached text file: notes.md\n\nfirst line\nsecond line\n"
    );
    assert_eq!(
        message_with_attachment("  Keep spacing  ", None),
        "Keep spacing"
    );
}

#[test]
fn sending_a_maximum_size_attachment_does_not_truncate_its_text() {
    let contents = "x".repeat(64 * 1024);
    let attachment = PendingAttachment {
        display_name: "full.txt".to_owned(),
        contents: contents.clone(),
    };
    let message = message_with_attachment("", Some(&attachment));

    assert!(message.ends_with(&contents));
    assert_eq!(
        message.len(),
        "Attached text file: full.txt\n\n".len() + contents.len()
    );
}
