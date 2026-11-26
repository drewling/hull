use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use hull_core::{ProjectId, SeatId};

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct PendingAttachment {
    pub(crate) display_name: String,
    pub(crate) contents: AttachmentContent,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) enum AttachmentContent {
    Image { media_type: String, bytes: Vec<u8> },
    File(Vec<u8>),
}

impl fmt::Debug for PendingAttachment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingAttachment")
            .field(
                "content_bytes",
                &match &self.contents {
                    AttachmentContent::Image { bytes, .. } | AttachmentContent::File(bytes) => {
                        bytes.len()
                    }
                },
            )
            .finish()
    }
}

type AttachmentDrafts = HashMap<(Option<ProjectId>, SeatId), Arc<PendingAttachment>>;

/// Shared host-lifetime state keeps each target's unsent file when its view is remounted.
#[derive(Clone, Default)]
pub(crate) struct ComposerAttachments {
    drafts: Arc<Mutex<AttachmentDrafts>>,
}

impl ComposerAttachments {
    pub(crate) fn get(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Option<Arc<PendingAttachment>> {
        self.drafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(project, seat))
            .cloned()
    }

    pub(crate) fn set(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        attachment: Arc<PendingAttachment>,
    ) {
        self.drafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((project, seat), attachment);
    }

    pub(crate) fn remove(&self, project: Option<ProjectId>, seat: SeatId) {
        let removed = self
            .drafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(project, seat));
        drop(removed);
    }

    pub(crate) fn remove_if_matches(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        expected: &Arc<PendingAttachment>,
    ) {
        let mut drafts = self.drafts.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (project, seat);
        if drafts
            .get(&key)
            .is_some_and(|current| Arc::ptr_eq(current, expected))
        {
            drop(drafts.remove(&key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AttachmentContent, ComposerAttachments, PendingAttachment};
    use hull_core::{ProjectId, SeatId};
    use std::sync::Arc;

    #[test]
    fn stale_send_cannot_remove_a_replacement_or_another_target_draft() {
        let drafts = ComposerAttachments::default();
        let first_target = (Some(ProjectId::new()), SeatId::new());
        let other_target = (Some(ProjectId::new()), SeatId::new());
        let first = Arc::new(PendingAttachment {
            display_name: "first.txt".to_owned(),
            contents: AttachmentContent::File(b"first".to_vec()),
        });
        let replacement = Arc::new(PendingAttachment {
            display_name: "replacement.txt".to_owned(),
            contents: AttachmentContent::File(b"replacement".to_vec()),
        });
        let other = Arc::new(PendingAttachment {
            display_name: "other.txt".to_owned(),
            contents: AttachmentContent::File(b"other".to_vec()),
        });

        drafts.set(first_target.0, first_target.1, first.clone());
        drafts.set(other_target.0, other_target.1, other.clone());
        drafts.set(first_target.0, first_target.1, replacement.clone());
        drafts.remove_if_matches(first_target.0, first_target.1, &first);

        assert_eq!(
            drafts.get(first_target.0, first_target.1),
            Some(replacement.clone())
        );
        assert_eq!(
            drafts.get(other_target.0, other_target.1),
            Some(other.clone())
        );

        drafts.remove_if_matches(first_target.0, first_target.1, &replacement);
        assert!(drafts.get(first_target.0, first_target.1).is_none());
    }
}
