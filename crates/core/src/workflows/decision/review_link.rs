use super::DecisionError;
use crate::{ArtifactRef, ProjectRelativePath};
use serde::{Deserialize, Serialize};
use url::Url;

const MAX_REVIEW_LINKS: usize = 8;
const MAX_REVIEW_LINK_LABEL_BYTES: usize = 128;
const MAX_REVIEW_LINK_TARGET_BYTES: usize = 2_048;
const MAX_REVIEW_LINK_MEDIA_TYPE_BYTES: usize = 256;

/// An inert, typed reference a reviewer may open explicitly.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewLink {
    Url {
        label: String,
        target: String,
    },
    ProjectFile {
        label: String,
        target: ProjectRelativePath,
    },
    Artifact {
        label: String,
        target: ArtifactRef,
    },
}

impl ReviewLink {
    /// Returns the inert label with control and bidirectional formatting characters removed.
    #[must_use]
    pub fn display_label(&self) -> String {
        self.label()
            .chars()
            .filter(|character| !character.is_control() && !is_bidi_control(*character))
            .collect()
    }

    fn label(&self) -> &str {
        match self {
            Self::Url { label, .. }
            | Self::ProjectFile { label, .. }
            | Self::Artifact { label, .. } => label,
        }
    }

    fn is_valid(&self, evidence: &[ArtifactRef]) -> bool {
        if self.label().trim().is_empty()
            || self.label().len() > MAX_REVIEW_LINK_LABEL_BYTES
            || self.display_label().trim().is_empty()
        {
            return false;
        }

        match self {
            Self::Url { target, .. } => {
                if target.len() > MAX_REVIEW_LINK_TARGET_BYTES {
                    return false;
                }
                let Ok(url) = Url::parse(target) else {
                    return false;
                };
                matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
            }
            Self::ProjectFile { target, .. } => {
                target.as_str().len() <= MAX_REVIEW_LINK_TARGET_BYTES
            }
            Self::Artifact { target, .. } => {
                target.path.as_str().len() <= MAX_REVIEW_LINK_TARGET_BYTES
                    && target.media_type.as_ref().is_none_or(|media_type| {
                        media_type.len() <= MAX_REVIEW_LINK_MEDIA_TYPE_BYTES
                    })
                    && evidence.iter().filter(|item| *item == target).count() == 1
            }
        }
    }

    fn has_same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Url { target: left, .. }, Self::Url { target: right, .. }) => left == right,
            (Self::ProjectFile { target: left, .. }, Self::ProjectFile { target: right, .. }) => {
                left == right
            }
            (Self::Artifact { target: left, .. }, Self::Artifact { target: right, .. }) => {
                left == right
            }
            _ => false,
        }
    }
}

pub(super) fn validate(
    review_links: &[ReviewLink],
    evidence: &[ArtifactRef],
) -> Result<(), DecisionError> {
    if review_links.len() > MAX_REVIEW_LINKS {
        return Err(DecisionError::InvalidReviewLinks);
    }
    for (index, link) in review_links.iter().enumerate() {
        if !link.is_valid(evidence)
            || review_links[..index]
                .iter()
                .any(|prior| prior.has_same_target(link))
        {
            return Err(DecisionError::InvalidReviewLinks);
        }
    }
    Ok(())
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}
