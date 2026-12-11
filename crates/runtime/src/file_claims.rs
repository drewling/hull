//! In-memory edit claims on shared files, keyed by the file's directory entry so two
//! checkouts of the same relative path never collide. A run ending releases its claims.

use crate::{Runtime, project_file_write::ProjectMutationEntryIdentity};
use hull_core::{ContentBlock, ContentHash, RunId, SeatId, ToolOutcome};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, SystemTime},
};
use tokio_util::sync::CancellationToken;

const MAX_SAVED_FILES: usize = 1024;

#[derive(Default)]
pub(super) struct FileClaims {
    held: HashMap<ProjectMutationEntryIdentity, (SeatId, RunId)>,
    saved: HashMap<ProjectMutationEntryIdentity, Saved>,
}

struct Saved {
    seat: SeatId,
    hash: Option<ContentHash>,
    at: SystemTime,
}

impl Runtime {
    pub(crate) fn file_claim_holder(
        &self,
        identity: &ProjectMutationEntryIdentity,
        seat: SeatId,
    ) -> Option<SeatId> {
        self.with_claims(|claims| {
            claims
                .held
                .get(identity)
                .map(|(holder, _)| *holder)
                .filter(|holder| *holder != seat)
        })
    }

    fn with_claims<T>(&self, update: impl FnOnce(&mut FileClaims) -> T) -> T {
        update(
            &mut self
                .inner
                .file_claims
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Marks the file as being edited by `seat`, or releases it. Returns the other holder on conflict.
    pub(crate) fn set_file_claim_if_active(
        &self,
        identity: &ProjectMutationEntryIdentity,
        (seat, run): (SeatId, RunId),
        claim: bool,
        cancellation: &CancellationToken,
    ) -> Result<Option<()>, SeatId> {
        self.with_claims(|claims| match claims.held.get(identity) {
            Some((holder, _)) if *holder != seat => Err(*holder),
            _ => {
                if cancellation.is_cancelled() {
                    return Ok(None);
                }
                if claim {
                    claims.held.insert(identity.clone(), (seat, run));
                } else {
                    claims.held.remove(identity);
                }
                Ok(Some(()))
            }
        })
    }

    pub(crate) fn release_file_claims(&self, run: RunId) {
        self.with_claims(|claims| claims.held.retain(|_, (_, held_run)| *held_run != run));
    }

    /// Notes that `seat` saved the file (`None` when it deleted it) and drops the seat's claim.
    pub(crate) fn record_file_saved(
        &self,
        identity: &ProjectMutationEntryIdentity,
        seat: SeatId,
        hash: Option<ContentHash>,
    ) {
        self.with_claims(|claims| {
            if claims
                .held
                .get(identity)
                .is_some_and(|(holder, _)| *holder == seat)
            {
                claims.held.remove(identity);
            }
            if claims.saved.len() >= MAX_SAVED_FILES
                && let Some(oldest) = claims
                    .saved
                    .iter()
                    .min_by_key(|(_, saved)| saved.at)
                    .map(|(key, _)| key.clone())
            {
                claims.saved.remove(&oldest);
            }
            claims.saved.insert(
                identity.clone(),
                Saved {
                    seat,
                    hash,
                    at: SystemTime::now(),
                },
            );
        });
    }

    /// The refusal message when another seat is editing the file.
    pub(crate) async fn file_claim_refusal(
        &self,
        identity: &ProjectMutationEntryIdentity,
        seat: SeatId,
    ) -> Option<String> {
        let holder = self.other_file_claim_holder(identity, seat)?;
        Some(self.file_claim_message(holder).await)
    }

    /// The refusal message for an already captured file-claim holder.
    pub(crate) async fn file_claim_message(&self, holder: SeatId) -> String {
        format!(
            "{} is editing this file",
            self.seat_display_name(holder).await
        )
    }

    pub(crate) fn other_file_claim_holder(
        &self,
        identity: &ProjectMutationEntryIdentity,
        seat: SeatId,
    ) -> Option<SeatId> {
        self.with_claims(|claims| claims.held.get(identity).map(|(holder, _)| *holder))
            .filter(|holder| *holder != seat)
    }

    /// Adds who is editing the file, or who saved the version just read, to a successful read.
    pub(crate) async fn annotate_file_read(
        &self,
        outcome: ToolOutcome,
        identity: Option<&ProjectMutationEntryIdentity>,
        reader: SeatId,
        (hash, path): (&ContentHash, &Path),
    ) -> ToolOutcome {
        let Some(identity) = identity else {
            return outcome;
        };
        let ToolOutcome::Success { mut content } = outcome else {
            return outcome;
        };
        let (holder, saved) = self.with_claims(|claims| {
            (
                claims.held.get(identity).map(|(holder, _)| *holder),
                claims
                    .saved
                    .get(identity)
                    .map(|saved| (saved.seat, saved.at, saved.hash.as_ref() == Some(hash))),
            )
        });
        let mut notes = Vec::new();
        if let Some(holder) = holder.filter(|holder| *holder != reader) {
            notes.push(format!(
                "{} is editing this file",
                self.seat_display_name(holder).await
            ));
        }
        match saved {
            Some((seat, at, true)) if seat != reader => notes.push(format!(
                "Saved by {} {}",
                self.seat_display_name(seat).await,
                time_ago(at)
            )),
            Some((_, _, false)) => {
                if let Ok(modified) = tokio::fs::metadata(path).await.and_then(|m| m.modified()) {
                    notes.push(format!("Last modified {}", time_ago(modified)));
                }
            }
            _ => {}
        }
        if notes.is_empty() {
            return ToolOutcome::Success { content };
        }
        content.push(ContentBlock::Text {
            text: format!("[{}]", notes.join(". ")),
        });
        ToolOutcome::Success { content }
    }

    pub(crate) async fn seat_display_name(&self, seat: SeatId) -> String {
        self.store_call(move |store| store.seat_label(seat))
            .await
            .ok()
            .flatten()
            .map_or_else(|| "Another seat".to_owned(), |(name, _)| name)
    }
}

fn time_ago(at: SystemTime) -> String {
    let seconds = SystemTime::now()
        .duration_since(at)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let (count, unit) = match seconds {
        0..60 => return "less than a minute ago".to_owned(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}
