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

struct AttachmentDraft {
    attachment: Arc<PendingAttachment>,
    scheduled: bool,
}

type AttachmentDrafts = HashMap<(Option<ProjectId>, SeatId), AttachmentDraft>;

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
            .map(|draft| draft.attachment.clone())
    }

    pub(crate) fn schedule(&self, project: Option<ProjectId>, seat: SeatId) -> Option<bool> {
        self.drafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(project, seat))
            .map(|draft| draft.scheduled)
    }

    pub(crate) fn set_schedule(&self, project: Option<ProjectId>, seat: SeatId, scheduled: bool) {
        if let Some(draft) = self
            .drafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&(project, seat))
        {
            draft.scheduled = scheduled;
        }
    }

    pub(crate) fn set(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        attachment: Arc<PendingAttachment>,
        scheduled: bool,
    ) {
        self.drafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                (project, seat),
                AttachmentDraft {
                    attachment,
                    scheduled,
                },
            );
    }

    pub(crate) fn remove_if_matches(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        expected: &Arc<PendingAttachment>,
    ) -> bool {
        let mut drafts = self.drafts.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (project, seat);
        if drafts
            .get(&key)
            .is_some_and(|current| Arc::ptr_eq(&current.attachment, expected))
        {
            drop(drafts.remove(&key));
            true
        } else {
            false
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

        drafts.set(first_target.0, first_target.1, first.clone(), true);
        drafts.set(other_target.0, other_target.1, other.clone(), true);
        drafts.set(first_target.0, first_target.1, replacement.clone(), false);
        drafts.remove_if_matches(first_target.0, first_target.1, &first);
        assert_eq!(drafts.schedule(first_target.0, first_target.1), Some(false));
        assert_eq!(drafts.schedule(other_target.0, other_target.1), Some(true));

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
        assert_eq!(drafts.schedule(first_target.0, first_target.1), None);
        assert_eq!(drafts.schedule(other_target.0, other_target.1), Some(true));
    }
}
