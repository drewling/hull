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
    Image {
        media_type: String,
        bytes: Arc<[u8]>,
    },
    File(Arc<[u8]>),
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
    attachments: Vec<Arc<PendingAttachment>>,
    scheduled: bool,
}

type AttachmentDrafts = HashMap<(Option<ProjectId>, SeatId), AttachmentDraft>;

/// Shared host-lifetime state keeps each target's unsent files when its view is remounted.
#[derive(Clone, Default)]
pub(crate) struct ComposerAttachments {
    drafts: Arc<Mutex<AttachmentDrafts>>,
}

impl ComposerAttachments {
    fn lock(&self) -> std::sync::MutexGuard<'_, AttachmentDrafts> {
        self.drafts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The target's unsent files in the order they were added; empty when there are none.
    pub(crate) fn get(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Vec<Arc<PendingAttachment>> {
        self.lock()
            .get(&(project, seat))
            .map(|draft| draft.attachments.clone())
            .unwrap_or_default()
    }

    pub(crate) fn schedule(&self, project: Option<ProjectId>, seat: SeatId) -> Option<bool> {
        self.lock()
            .get(&(project, seat))
            .map(|draft| draft.scheduled)
    }

    pub(crate) fn set_schedule(&self, project: Option<ProjectId>, seat: SeatId, scheduled: bool) {
        if let Some(draft) = self.lock().get_mut(&(project, seat)) {
            draft.scheduled = scheduled;
        }
    }

    /// Appends files to the target's draft, after any it already holds.
    pub(crate) fn add(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        attachments: impl IntoIterator<Item = Arc<PendingAttachment>>,
        scheduled: bool,
    ) {
        let mut drafts = self.lock();
        let draft = drafts.entry((project, seat)).or_insert(AttachmentDraft {
            attachments: Vec::new(),
            scheduled,
        });
        draft.scheduled = scheduled;
        draft.attachments.extend(attachments);
        if draft.attachments.is_empty() {
            drafts.remove(&(project, seat));
        }
    }

    /// Removes exactly these files from the target's draft, leaving any added since, and reports
    /// whether any was still there.
    pub(crate) fn remove(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        expected: &[Arc<PendingAttachment>],
    ) -> bool {
        let mut drafts = self.lock();
        let key = (project, seat);
        let Some(draft) = drafts.get_mut(&key) else {
            return false;
        };
        let before = draft.attachments.len();
        draft
            .attachments
            .retain(|current| !expected.iter().any(|sent| Arc::ptr_eq(current, sent)));
        let removed = draft.attachments.len() != before;
        if draft.attachments.is_empty() {
            drafts.remove(&key);
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::{AttachmentContent, ComposerAttachments, PendingAttachment};
    use hull_core::{ProjectId, SeatId};
    use std::sync::Arc;

    #[test]
    fn removing_sent_files_keeps_files_added_since_and_other_targets() {
        let drafts = ComposerAttachments::default();
        let target = (Some(ProjectId::new()), SeatId::new());
        let other_target = (Some(ProjectId::new()), SeatId::new());
        let file = |name: &str| {
            Arc::new(PendingAttachment {
                display_name: name.to_owned(),
                contents: AttachmentContent::File(name.as_bytes().into()),
            })
        };
        let (first, second, later, other) = (file("a"), file("b"), file("c"), file("d"));

        drafts.add(target.0, target.1, [first.clone(), second.clone()], true);
        drafts.add(other_target.0, other_target.1, [other.clone()], true);
        drafts.add(target.0, target.1, [later.clone()], false);
        assert_eq!(
            drafts.get(target.0, target.1),
            [first.clone(), second.clone(), later.clone()]
        );

        assert!(drafts.remove(target.0, target.1, &[first.clone(), second.clone()]));
        assert!(!drafts.remove(target.0, target.1, &[first]));
        assert_eq!(drafts.get(target.0, target.1), std::slice::from_ref(&later));
        assert_eq!(drafts.schedule(target.0, target.1), Some(false));
        assert_eq!(drafts.get(other_target.0, other_target.1), [other]);

        assert!(drafts.remove(target.0, target.1, &[later]));
        assert!(drafts.get(target.0, target.1).is_empty());
        assert_eq!(drafts.schedule(target.0, target.1), None);
        assert_eq!(drafts.schedule(other_target.0, other_target.1), Some(true));
    }
}
