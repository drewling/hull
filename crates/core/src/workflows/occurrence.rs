use super::{IANA_TZDATA_REVISION, OccurrenceId, RoutineId, RoutineRevision};
use crate::{CommandId, QueueItemId, RunId, TaskId, Timestamp, WakeId};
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
        tzdata_revision: String,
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
    pub obligation: Option<QueueItemId>,
    pub wake: Option<WakeId>,
    pub run: Option<RunId>,
    pub created_at: Timestamp,
    pub delivered_at: Option<Timestamp>,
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
        tzdata_revision: String,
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
    InvalidTzdataRevision,
    TimestampOutOfRange,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "state", rename_all = "snake_case")]
pub enum OccurrenceDisposition {
    Pending,
    Held {
        reason: HoldReason,
    },
    Skipped {
        reason: SkipReason,
    },
    Coalesced {
        into: OccurrenceId,
        covered: NominalRange,
        count: u64,
    },
    Enqueued,
    Delivered,
    Running,
    Interrupted,
    Completed,
    Cancelled,
    Failed {
        reason: OccurrenceFailureReason,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceFailureReason {
    TargetUnavailable,
    AuthorizationDenied,
    CredentialUnavailable,
    AdmissionRejected,
    EffectUncertain,
    ExecutionFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldReason {
    HumanControl,
    ActiveOccurrence,
    ResolutionError,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    DstGap,
    RoutinePaused,
    ExplicitSkip,
    SupersededByCatchUp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NominalRange {
    pub first: NominalScheduledOccurrenceKey,
    pub last: NominalScheduledOccurrenceKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum OccurrenceError {
    #[error("command ID was reused with a different payload")]
    IdempotencyPayloadConflict,
    #[error("scheduled occurrence key was reused with different pinned inputs")]
    ScheduledKeyPayloadConflict,
    #[error("routine revision is missing")]
    MissingRoutineRevision,
    #[error("routine revision is stale")]
    StaleRoutineRevision,
    #[error("occurrence transition is invalid")]
    InvalidTransition,
    #[error("occurrence range is invalid")]
    InvalidRange,
    #[error("occurrence range must not be empty")]
    EmptyRange,
    #[error("occurrence count overflowed")]
    CountOverflow,
    #[error("occurrence scope does not match routine scope")]
    ScopeMismatch,
    #[error("occurrence target is not authorized")]
    TargetNotAuthorized,
    #[error("routine already has an active occurrence")]
    ActiveOccurrenceExists,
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

    fn validate_disposition(&self) -> Result<(), OccurrenceError> {
        match (&self.timing, &self.disposition) {
            (
                OccurrenceTiming::Scheduled {
                    resolution: OccurrenceResolution::Error { .. },
                },
                OccurrenceDisposition::Held {
                    reason: HoldReason::ResolutionError,
                },
            )
            | (
                OccurrenceTiming::Scheduled {
                    resolution: OccurrenceResolution::SkippedGap { .. },
                },
                OccurrenceDisposition::Skipped {
                    reason: SkipReason::DstGap,
                },
            ) => {
                if self.has_work_links() {
                    Err(OccurrenceError::ResolutionBlocked)
                } else {
                    Ok(())
                }
            }
            (
                OccurrenceTiming::Scheduled {
                    resolution:
                        OccurrenceResolution::Error { .. } | OccurrenceResolution::SkippedGap { .. },
                },
                _,
            ) => Err(OccurrenceError::ResolutionBlocked),
            (
                OccurrenceTiming::Scheduled {
                    resolution: OccurrenceResolution::Resolved { .. },
                },
                OccurrenceDisposition::Skipped {
                    reason: SkipReason::DstGap,
                }
                | OccurrenceDisposition::Held {
                    reason: HoldReason::ResolutionError,
                },
            )
            | (
                OccurrenceTiming::RunNow { .. },
                OccurrenceDisposition::Skipped {
                    reason: SkipReason::RoutinePaused | SkipReason::DstGap,
                }
                | OccurrenceDisposition::Held {
                    reason: HoldReason::ResolutionError,
                },
            ) => Err(OccurrenceError::InvalidTransition),
            (
                _,
                OccurrenceDisposition::Coalesced {
                    into,
                    covered,
                    count,
                },
            ) => {
                if *count == 0 || *into == self.id {
                    return Err(OccurrenceError::EmptyRange);
                }
                covered.validate()?;
                let OccurrenceKey::Scheduled(key) = &self.key else {
                    return Err(OccurrenceError::InvalidRange);
                };
                if !covered.contains(key) {
                    return Err(OccurrenceError::InvalidRange);
                }
                if self.has_work_links() {
                    return Err(OccurrenceError::InvalidTransition);
                }
                Ok(())
            }
            (_, OccurrenceDisposition::Skipped { .. }) if self.has_work_links() => {
                Err(OccurrenceError::InvalidTransition)
            }
            _ => Ok(()),
        }
    }

    fn validate_observations(&self) -> Result<(), OccurrenceError> {
        let observations_valid = match &self.disposition {
            OccurrenceDisposition::Pending
            | OccurrenceDisposition::Held { .. }
            | OccurrenceDisposition::Skipped { .. }
            | OccurrenceDisposition::Coalesced { .. }
            | OccurrenceDisposition::Enqueued => {
                self.delivered_at.is_none()
                    && self.started_at.is_none()
                    && self.finished_at.is_none()
            }
            OccurrenceDisposition::Delivered => {
                self.delivered_at.is_some()
                    && self.started_at.is_none()
                    && self.finished_at.is_none()
            }
            OccurrenceDisposition::Running | OccurrenceDisposition::Interrupted => {
                self.delivered_at.is_some()
                    && self.started_at.is_some()
                    && self.finished_at.is_none()
            }
            OccurrenceDisposition::Completed => {
                self.delivered_at.is_some()
                    && self.started_at.is_some()
                    && self.finished_at.is_some()
            }
            OccurrenceDisposition::Cancelled | OccurrenceDisposition::Failed { .. } => {
                self.finished_at.is_some()
            }
        };
        if !observations_valid
            || self
                .delivered_at
                .is_some_and(|delivered| delivered < self.created_at)
            || self.started_at.is_some_and(|started| {
                self.delivered_at
                    .is_none_or(|delivered| started < delivered)
            })
            || self.finished_at.is_some_and(|finished| {
                finished < self.created_at
                    || self
                        .delivered_at
                        .is_some_and(|delivered| finished < delivered)
                    || self.started_at.is_some_and(|started| finished < started)
            })
        {
            return Err(OccurrenceError::InvalidTransition);
        }
        Ok(())
    }

    fn has_work_links(&self) -> bool {
        self.task.is_some()
            || self.obligation.is_some()
            || self.wake.is_some()
            || self.run.is_some()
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
            Err(OccurrenceError::InvalidRange)
        }
        (
            NominalScheduledOccurrenceKey::OneOff { at, .. },
            OccurrenceResolution::Resolved { scheduled_for, .. },
        ) if at != scheduled_for => Err(OccurrenceError::InvalidRange),
        (
            NominalScheduledOccurrenceKey::Recurring {
                local,
                zone_name,
                tzdata_revision,
                ..
            },
            OccurrenceResolution::SkippedGap {
                local: resolution_local,
                zone_name: resolution_zone,
                tzdata_revision: resolution_revision,
            },
        ) if local != resolution_local
            || zone_name != resolution_zone
            || tzdata_revision != resolution_revision
            || !valid_pinned_zone(zone_name, tzdata_revision) =>
        {
            Err(OccurrenceError::InvalidRange)
        }
        (
            NominalScheduledOccurrenceKey::Recurring {
                zone_name,
                tzdata_revision,
                ..
            },
            OccurrenceResolution::Resolved { .. },
        ) if !valid_pinned_zone(zone_name, tzdata_revision) => Err(OccurrenceError::InvalidRange),
        _ => Ok(()),
    }
}

fn valid_pinned_zone(name: &str, revision: &str) -> bool {
    revision == IANA_TZDATA_REVISION
        && super::ValidatedZone::parse(name)
            .is_ok_and(|zone| zone.name() == name && zone.tzdata_revision() == revision)
}

impl NominalRange {
    /// Checks that both endpoints belong to the same routine and form an ordered range.
    ///
    /// # Errors
    ///
    /// Returns [`OccurrenceError`] when endpoints have incompatible identities or are not ordered.
    pub fn validate(&self) -> Result<(), OccurrenceError> {
        let (first_routine, first_revision) = self.first.routine_revision();
        let (last_routine, last_revision) = self.last.routine_revision();
        if first_routine != last_routine || first_revision != last_revision {
            return Err(OccurrenceError::InvalidRange);
        }
        match (&self.first, &self.last) {
            (
                NominalScheduledOccurrenceKey::OneOff { at: first, .. },
                NominalScheduledOccurrenceKey::OneOff { at: last, .. },
            ) if first <= last => Ok(()),
            (
                NominalScheduledOccurrenceKey::Recurring {
                    local: first,
                    zone_name: first_zone,
                    tzdata_revision: first_tzdata,
                    ..
                },
                NominalScheduledOccurrenceKey::Recurring {
                    local: last,
                    zone_name: last_zone,
                    tzdata_revision: last_tzdata,
                    ..
                },
            ) if first <= last
                && first_zone == last_zone
                && valid_pinned_zone(first_zone, first_tzdata)
                && first_tzdata == last_tzdata
                && valid_pinned_zone(last_zone, last_tzdata) =>
            {
                Ok(())
            }
            _ => Err(OccurrenceError::InvalidRange),
        }
    }

    fn contains(&self, key: &NominalScheduledOccurrenceKey) -> bool {
        if self.validate().is_err() {
            return false;
        }
        let (first_routine, first_revision) = self.first.routine_revision();
        if key.routine_revision() != (first_routine, first_revision) {
            return false;
        }
        match (&self.first, key, &self.last) {
            (
                NominalScheduledOccurrenceKey::OneOff { at: first, .. },
                NominalScheduledOccurrenceKey::OneOff { at, .. },
                NominalScheduledOccurrenceKey::OneOff { at: last, .. },
            ) => first <= at && at <= last,
            (
                NominalScheduledOccurrenceKey::Recurring {
                    local: first,
                    zone_name: first_zone,
                    tzdata_revision: first_tzdata,
                    ..
                },
                NominalScheduledOccurrenceKey::Recurring {
                    local,
                    zone_name,
                    tzdata_revision,
                    ..
                },
                NominalScheduledOccurrenceKey::Recurring {
                    local: last,
                    zone_name: last_zone,
                    tzdata_revision: last_tzdata,
                    ..
                },
            ) => {
                first_zone == zone_name
                    && zone_name == last_zone
                    && first_tzdata == tzdata_revision
                    && tzdata_revision == last_tzdata
                    && first <= local
                    && local <= last
            }
            _ => false,
        }
    }
}

impl NominalScheduledOccurrenceKey {
    pub(super) fn routine_revision(&self) -> (RoutineId, RoutineRevision) {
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
mod tests {
    use super::*;

    fn routine_revision() -> (RoutineId, RoutineRevision) {
        (RoutineId::new(), RoutineRevision::FIRST)
    }

    fn scheduled_occurrence(
        key: NominalScheduledOccurrenceKey,
        resolution: OccurrenceResolution,
        disposition: OccurrenceDisposition,
    ) -> Occurrence {
        let (routine, routine_revision) = match &key {
            NominalScheduledOccurrenceKey::OneOff {
                routine, revision, ..
            }
            | NominalScheduledOccurrenceKey::Recurring {
                routine, revision, ..
            } => (*routine, *revision),
        };
        Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::Scheduled(key),
            routine,
            routine_revision,
            timing: OccurrenceTiming::Scheduled { resolution },
            disposition,
            task: None,
            obligation: None,
            wake: None,
            run: None,
            created_at: Timestamp::now(),
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        }
    }

    #[test]
    fn skipped_dst_gap_is_recordable_without_fabricated_work_links() {
        let (routine, revision) = routine_revision();
        let local = jiff::civil::date(2026, 3, 8).at(2, 30, 0, 0);
        let key = NominalScheduledOccurrenceKey::Recurring {
            routine,
            revision,
            local,
            zone_name: "America/New_York".to_owned(),
            tzdata_revision: "2026e".to_owned(),
        };
        let occurrence = scheduled_occurrence(
            key.clone(),
            OccurrenceResolution::SkippedGap {
                local,
                zone_name: "America/New_York".to_owned(),
                tzdata_revision: "2026e".to_owned(),
            },
            OccurrenceDisposition::Skipped {
                reason: SkipReason::DstGap,
            },
        );
        assert!(occurrence.validate().is_ok());

        let mut invalid = scheduled_occurrence(
            key,
            OccurrenceResolution::SkippedGap {
                local,
                zone_name: "America/New_York".to_owned(),
                tzdata_revision: "2026e".to_owned(),
            },
            OccurrenceDisposition::Enqueued,
        );
        invalid.task = Some(crate::TaskId::new());
        assert_eq!(invalid.validate(), Err(OccurrenceError::ResolutionBlocked));
    }

    #[test]
    fn occurrence_requires_matching_routine_revision_and_lifecycle_observations() {
        let (routine, revision) = routine_revision();
        let scheduled_for = Timestamp::now();
        let key = NominalScheduledOccurrenceKey::OneOff {
            routine,
            revision,
            at: scheduled_for,
        };
        let mut occurrence = scheduled_occurrence(
            key,
            OccurrenceResolution::Resolved {
                scheduled_for,
                offset_seconds: 0,
            },
            OccurrenceDisposition::Completed,
        );
        assert_eq!(
            occurrence.validate(),
            Err(OccurrenceError::InvalidTransition)
        );
        occurrence.delivered_at = Some(Timestamp::now());
        occurrence.started_at = occurrence.delivered_at;
        occurrence.finished_at = occurrence.started_at;
        assert!(occurrence.validate().is_ok());
        occurrence.routine_revision = RoutineRevision::new(2).unwrap();
        assert_eq!(
            occurrence.validate(),
            Err(OccurrenceError::StaleRoutineRevision)
        );
    }

    #[test]
    fn human_control_hold_preserves_existing_work_links() {
        let (routine, revision) = routine_revision();
        let at = Timestamp::now();
        let mut occurrence = scheduled_occurrence(
            NominalScheduledOccurrenceKey::OneOff {
                routine,
                revision,
                at,
            },
            OccurrenceResolution::Resolved {
                scheduled_for: at,
                offset_seconds: 0,
            },
            OccurrenceDisposition::Held {
                reason: HoldReason::HumanControl,
            },
        );
        occurrence.task = Some(TaskId::new());
        occurrence.obligation = Some(QueueItemId::new());
        occurrence.wake = Some(WakeId::new());
        occurrence.run = Some(RunId::new());
        assert!(occurrence.validate().is_ok());
    }

    #[test]
    fn pre_dispatch_failure_has_a_reason_without_fabricated_delivery_or_start() {
        let (routine, revision) = routine_revision();
        let created_at = Timestamp::now();
        let command = CommandId::new();
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::RunNow { command },
            routine,
            routine_revision: revision,
            timing: OccurrenceTiming::RunNow {
                requested_at: created_at,
            },
            disposition: OccurrenceDisposition::Failed {
                reason: OccurrenceFailureReason::CredentialUnavailable,
            },
            task: None,
            obligation: None,
            wake: None,
            run: None,
            created_at,
            delivered_at: None,
            started_at: None,
            finished_at: Some(created_at),
            result: None,
        };
        assert!(occurrence.validate().is_ok());

        let mut unfinished = occurrence;
        unfinished.finished_at = None;
        assert_eq!(
            unfinished.validate(),
            Err(OccurrenceError::InvalidTransition)
        );
    }

    #[test]
    fn run_now_keeps_command_identity_separate_from_requested_time() {
        let (routine, revision) = routine_revision();
        let command = CommandId::new();
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::RunNow { command },
            routine,
            routine_revision: revision,
            timing: OccurrenceTiming::RunNow {
                requested_at: Timestamp::now(),
            },
            disposition: OccurrenceDisposition::Pending,
            task: None,
            obligation: None,
            wake: None,
            run: None,
            created_at: Timestamp::now(),
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        };
        assert!(occurrence.validate().is_ok());
    }

    #[test]
    fn coalesced_occurrence_must_be_covered_by_a_consistent_nominal_range() {
        let (routine, revision) = routine_revision();
        let recurring_key = |day| NominalScheduledOccurrenceKey::Recurring {
            routine,
            revision,
            local: jiff::civil::date(2026, 1, day).at(9, 0, 0, 0),
            zone_name: "America/Los_Angeles".to_owned(),
            tzdata_revision: super::IANA_TZDATA_REVISION.to_owned(),
        };
        let covered = NominalRange {
            first: recurring_key(1),
            last: recurring_key(3),
        };
        assert!(covered.validate().is_ok());
        let mut occurrence = scheduled_occurrence(
            recurring_key(2),
            OccurrenceResolution::Resolved {
                scheduled_for: Timestamp::now(),
                offset_seconds: -28_800,
            },
            OccurrenceDisposition::Coalesced {
                into: OccurrenceId::new(),
                covered,
                count: 3,
            },
        );
        assert!(occurrence.validate().is_ok());

        occurrence.key = OccurrenceKey::Scheduled(recurring_key(4));
        assert_eq!(occurrence.validate(), Err(OccurrenceError::InvalidRange));

        let different_zone = NominalRange {
            first: recurring_key(1),
            last: NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local: jiff::civil::date(2026, 1, 3).at(9, 0, 0, 0),
                zone_name: "America/New_York".to_owned(),
                tzdata_revision: super::IANA_TZDATA_REVISION.to_owned(),
            },
        };
        assert_eq!(
            different_zone.validate(),
            Err(OccurrenceError::InvalidRange)
        );
    }
}
