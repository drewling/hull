use super::{AttachmentContent, AttachmentError, read_attachment};

#[test]
fn text_attachments_accept_full_utf8_content_without_extension_restrictions() {
    let directory = tempfile::tempdir().unwrap();
    let markdown = directory.path().join("notes.MD");
    std::fs::write(&markdown, "# notes\nhello").unwrap();

    let attachment = read_attachment(&markdown).unwrap();
    assert_eq!(attachment.display_name, "notes.MD");
    assert!(
        matches!(attachment.contents, AttachmentContent::File(bytes) if bytes == b"# notes\nhello")
    );

    let text = directory.path().join("source.rs");
    std::fs::write(&text, vec![b'a'; 1024 * 1024 + 1]).unwrap();
    assert!(
        matches!(read_attachment(&text).unwrap().contents, AttachmentContent::File(bytes) if bytes.len() == 1024 * 1024 + 1)
    );
}

#[test]
fn attachments_keep_binary_bytes_and_reject_non_files() {
    let directory = tempfile::tempdir().unwrap();
    let invalid = directory.path().join("invalid.md");
    std::fs::write(&invalid, [0xff, 0xfe]).unwrap();
    assert!(
        matches!(read_attachment(&invalid).unwrap().contents, AttachmentContent::File(bytes) if bytes == [0xff, 0xfe])
    );

    let text_with_nul = directory.path().join("with-nul.txt");
    std::fs::write(&text_with_nul, b"before\0after").unwrap();
    assert!(matches!(
        read_attachment(&text_with_nul).unwrap().contents,
        AttachmentContent::File(bytes) if bytes == b"before\0after"
    ));

    let large = directory.path().join("large.weird");
    std::fs::write(&large, vec![0xff; 5 * 1024 * 1024 + 1]).unwrap();
    assert_eq!(read_attachment(&large), Err(AttachmentError::FileTooLarge));

    let non_file = directory.path().join("folder.txt");
    std::fs::create_dir(&non_file).unwrap();
    assert_eq!(read_attachment(&non_file), Err(AttachmentError::ReadFailed));
}

#[test]
fn image_attachments_accept_png_and_jpeg_with_a_five_mib_limit() {
    let directory = tempfile::tempdir().unwrap();
    let png = directory.path().join("image.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(5 * 1024 * 1024, 0);
    std::fs::write(&png, &bytes).unwrap();
    assert!(
        matches!(read_attachment(&png).unwrap().contents, AttachmentContent::Image { media_type, bytes: image } if media_type == "image/png" && image == bytes)
    );
    bytes.push(0);
    std::fs::write(&png, bytes).unwrap();
    assert_eq!(read_attachment(&png), Err(AttachmentError::ImageTooLarge));
    let jpeg = directory.path().join("image.jpg");
    std::fs::write(&jpeg, [0xff, 0xd8, 0xff, 0]).unwrap();
    assert!(matches!(
        read_attachment(&jpeg).unwrap().contents,
        AttachmentContent::Image { media_type, .. } if media_type == "image/jpeg"
    ));
    let mut bytes = vec![0xff, 0xd8, 0xff];
    bytes.resize(5 * 1024 * 1024 + 1, 0);
    std::fs::write(&jpeg, bytes).unwrap();
    assert_eq!(read_attachment(&jpeg), Err(AttachmentError::ImageTooLarge));
}

#[test]
fn attachment_display_name_drops_control_and_bidi_characters() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("notes\u{202e}.txt");
    std::fs::write(&path, "contents").unwrap();

    let attachment = read_attachment(&path).unwrap();
    assert_eq!(attachment.display_name, "notes.txt");
}
