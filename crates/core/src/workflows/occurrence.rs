use super::{OccurrenceId, RoutineId, RoutineRevision};
use crate::{CommandId, RunId, TaskId, Timestamp, WakeId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "key", rename_all = "snake_case")]
pub enum OccurrenceKey {
    Scheduled(NominalScheduledOccurrenceKey),
    RunNow { command: CommandId },
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "key", rename_all = "snake_case")]
pub enum NominalScheduledOccurrenceKey {
    OneOff {
        routine: RoutineId,
        revision: RoutineRevision,
        at: Timestamp,
    },
    Recurring {
        routine: RoutineId,
        revision: RoutineRevision,
        local: jiff::civil::DateTime,
        zone_name: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Occurrence {
    pub id: OccurrenceId,
    pub key: OccurrenceKey,
    pub routine: RoutineId,
    pub routine_revision: RoutineRevision,
    pub timing: OccurrenceTiming,
    pub disposition: OccurrenceDisposition,
    pub task: Option<TaskId>,
    pub wake: Option<WakeId>,
    pub run: Option<RunId>,
    pub created_at: Timestamp,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub result: Option<crate::ArtifactRef>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "timing", rename_all = "snake_case")]
pub enum OccurrenceTiming {
    Scheduled { resolution: OccurrenceResolution },
    RunNow { requested_at: Timestamp },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "resolution", rename_all = "snake_case")]
pub enum OccurrenceResolution {
    Resolved {
        scheduled_for: Timestamp,
        offset_seconds: i32,
    },
    SkippedGap {
        local: jiff::civil::DateTime,
        zone_name: String,
    },
    Error {
        reason: OccurrenceResolutionError,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceResolutionError {
    InvalidZone,
    UnknownZone,
    ForbiddenUnknownZone,
    InvalidCivilTime,
    UnclassifiedLocalTime,
    MissingTzdata,
    TimestampOutOfRange,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "state", rename_all = "snake_case")]
pub enum OccurrenceDisposition {
    Pending,
    Running,
    Interrupted,
    Completed,
    Cancelled,
    Failed { reason: OccurrenceFailureReason },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceFailureReason {
    TargetUnavailable,
    AuthorizationDenied,
    CredentialUnavailable,
    AdmissionRejected,
    ExecutionFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum OccurrenceError {
    #[error("routine revision is stale")]
    StaleRoutineRevision,
    #[error("occurrence transition is invalid")]
    InvalidTransition,
    #[error("occurrence time does not match its key")]
    InvalidKey,
    #[error("occurrence scope does not match routine scope")]
    ScopeMismatch,
    #[error("occurrence resolution blocks execution")]
    ResolutionBlocked,
}

impl Occurrence {
    /// Verifies timing, nominal identity, resolution, and execution disposition agree.
    ///
    /// # Errors
    ///
    /// Returns an [`OccurrenceError`] when identity, resolution, disposition, work links, or lifecycle timestamps conflict.
    pub fn validate(&self) -> Result<(), OccurrenceError> {
        let (key_routine, key_revision) = self.routine_revision_for_key();
        if self.routine != key_routine {
            return Err(OccurrenceError::ScopeMismatch);
        }
        if self.routine_revision != key_revision {
            return Err(OccurrenceError::StaleRoutineRevision);
        }
        match (&self.key, &self.timing) {
            (OccurrenceKey::RunNow { .. }, OccurrenceTiming::RunNow { .. }) => {}
            (OccurrenceKey::Scheduled(key), OccurrenceTiming::Scheduled { resolution }) => {
                validate_resolution_key(key, resolution)?;
            }
            _ => return Err(OccurrenceError::InvalidTransition),
        }
        self.validate_disposition()?;
        self.validate_observations()
    }

    /// Only resolved times create work; DST gaps and resolution errors just advance the schedule.
    fn validate_disposition(&self) -> Result<(), OccurrenceError> {
        match &self.timing {
            OccurrenceTiming::Scheduled {
                resolution:
                    OccurrenceResolution::Error { .. } | OccurrenceResolution::SkippedGap { .. },
            } => Err(OccurrenceError::ResolutionBlocked),
            _ => Ok(()),
        }
    }

    fn validate_observations(&self) -> Result<(), OccurrenceError> {
        let observations_valid = match &self.disposition {
            OccurrenceDisposition::Pending => {
                self.started_at.is_none() && self.finished_at.is_none()
            }
            OccurrenceDisposition::Running | OccurrenceDisposition::Interrupted => {
                self.started_at.is_some() && self.finished_at.is_none()
            }
            OccurrenceDisposition::Completed => {
                self.started_at.is_some() && self.finished_at.is_some()
            }
            OccurrenceDisposition::Cancelled | OccurrenceDisposition::Failed { .. } => {
                self.finished_at.is_some()
            }
        };
        if !observations_valid
            || self
                .started_at
                .is_some_and(|started| started < self.created_at)
            || self.finished_at.is_some_and(|finished| {
                finished < self.created_at
                    || self.started_at.is_some_and(|started| finished < started)
            })
        {
            return Err(OccurrenceError::InvalidTransition);
        }
        Ok(())
    }

    fn routine_revision_for_key(&self) -> (RoutineId, RoutineRevision) {
        match &self.key {
            OccurrenceKey::Scheduled(
                NominalScheduledOccurrenceKey::OneOff {
                    routine, revision, ..
                }
                | NominalScheduledOccurrenceKey::Recurring {
                    routine, revision, ..
                },
            ) => (*routine, *revision),
            OccurrenceKey::RunNow { .. } => (self.routine, self.routine_revision),
        }
    }
}

fn validate_resolution_key(
    key: &NominalScheduledOccurrenceKey,
    resolution: &OccurrenceResolution,
) -> Result<(), OccurrenceError> {
    match (key, resolution) {
        (NominalScheduledOccurrenceKey::OneOff { .. }, OccurrenceResolution::SkippedGap { .. }) => {
            Err(OccurrenceError::InvalidKey)
        }
        (
            NominalScheduledOccurrenceKey::OneOff { at, .. },
            OccurrenceResolution::Resolved { scheduled_for, .. },
        ) if at != scheduled_for => Err(OccurrenceError::InvalidKey),
        (
            NominalScheduledOccurrenceKey::Recurring {
                local, zone_name, ..
            },
            OccurrenceResolution::SkippedGap {
                local: resolution_local,
                zone_name: resolution_zone,
            },
        ) if local != resolution_local
            || zone_name != resolution_zone
            || !valid_zone(zone_name) =>
        {
            Err(OccurrenceError::InvalidKey)
        }
        (
            NominalScheduledOccurrenceKey::Recurring { zone_name, .. },
            OccurrenceResolution::Resolved { .. },
        ) if !valid_zone(zone_name) => Err(OccurrenceError::InvalidKey),
        _ => Ok(()),
    }
}

fn valid_zone(name: &str) -> bool {
    super::ValidatedZone::parse(name).is_ok_and(|zone| zone.name() == name)
}

impl NominalScheduledOccurrenceKey {
    #[must_use]
    pub fn routine_revision(&self) -> (RoutineId, RoutineRevision) {
        match self {
            Self::OneOff {
                routine, revision, ..
            }
            | Self::Recurring {
                routine, revision, ..
            } => (*routine, *revision),
        }
    }
}

#[cfg(test)]
mod tests;
