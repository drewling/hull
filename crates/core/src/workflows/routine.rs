use super::{NominalScheduledOccurrenceKey, RoutineId, RoutineRevision};
use crate::{ArtifactRef, Scope, SeatId, SourceRevision, Timestamp};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

pub const IANA_TZDATA_REVISION: &str = "2026e";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineDefinition {
    pub id: RoutineId,
    pub revision: RoutineRevision,
    pub scope: Scope,
    pub target: SeatId,
    pub work: PinnedRoutineWork,
    pub recurrence: Recurrence,
    pub enabled: bool,
    pub missed_policy: MissedRunPolicy,
    pub paused_ranges: Vec<PausedRange>,
    pub next_due: Option<NextDue>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PinnedRoutineWork {
    pub outcome: String,
    pub done_condition: String,
    pub payload: ArtifactRef,
    pub source_revision: SourceRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "schedule", rename_all = "snake_case")]
pub enum Recurrence {
    OneOff {
        at: Timestamp,
    },
    Daily {
        at_local: jiff::civil::Time,
        zone: ValidatedZone,
    },
    Weekly {
        #[serde(with = "weekday_serde")]
        weekdays: Vec<jiff::civil::Weekday>,
        at_local: jiff::civil::Time,
        zone: ValidatedZone,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ValidatedZone {
    name: String,
    tzdata_revision: String,
}

#[derive(Deserialize)]
struct ValidatedZoneRepr {
    name: String,
    tzdata_revision: String,
}

impl ValidatedZone {
    /// Resolves a canonical IANA name against the pinned bundled timezone database.
    ///
    /// # Errors
    ///
    /// Returns a [`RoutineError`] when the zone is empty, unknown, forbidden, or unavailable.
    pub fn parse(name: &str) -> Result<Self, RoutineError> {
        let database = jiff::tz::TimeZoneDatabase::bundled();
        if name.trim().is_empty() {
            return Err(RoutineError::InvalidZone);
        }
        if name.eq_ignore_ascii_case("Etc/Unknown") {
            return Err(RoutineError::ForbiddenUnknownZone);
        }
        let zone = database.get(name).map_err(|_| {
            if database.is_definitively_empty() {
                RoutineError::MissingTzdata
            } else {
                RoutineError::UnknownZone
            }
        })?;
        if zone.is_unknown() {
            return Err(RoutineError::ForbiddenUnknownZone);
        }
        let canonical = zone.iana_name().ok_or(RoutineError::InvalidZone)?;
        Ok(Self {
            name: canonical.to_owned(),
            tzdata_revision: IANA_TZDATA_REVISION.to_owned(),
        })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn tzdata_revision(&self) -> &str {
        &self.tzdata_revision
    }
}

impl<'de> Deserialize<'de> for ValidatedZone {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let repr = ValidatedZoneRepr::deserialize(deserializer)?;
        let zone = Self::parse(&repr.name).map_err(serde::de::Error::custom)?;
        if zone.tzdata_revision != repr.tzdata_revision {
            return Err(serde::de::Error::custom(
                RoutineError::InvalidTzdataRevision,
            ));
        }
        Ok(zone)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedRunPolicy {
    CoalesceLatestWithin24Hours,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PausedRange {
    pub paused_at: Timestamp,
    pub resumed_at: Option<Timestamp>,
    pub first: Option<NominalScheduledOccurrenceKey>,
    pub last: Option<NominalScheduledOccurrenceKey>,
    pub skipped_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NextDue {
    pub nominal: NominalScheduledOccurrenceKey,
    pub resolved_at: Option<Timestamp>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum RoutineError {
    #[error("routine outcome must not be empty")]
    EmptyOutcome,
    #[error("routine done condition must not be empty")]
    EmptyDoneCondition,
    #[error("routine work payload is required")]
    MissingWorkPayload,
    #[error("routine scope is invalid")]
    InvalidScope,
    #[error("routine target is not authorized")]
    TargetNotAuthorized,
    #[error("weekly recurrence must select at least one weekday")]
    EmptyWeekdays,
    #[error("weekly recurrence contains duplicate weekdays")]
    DuplicateWeekday,
    #[error("weekly weekdays are not in canonical order")]
    NonCanonicalWeekdays,
    #[error("civil time is invalid")]
    InvalidCivilTime,
    #[error("time zone is invalid")]
    InvalidZone,
    #[error("time zone is not in the pinned database")]
    UnknownZone,
    #[error("Etc/Unknown is not a valid routine time zone")]
    ForbiddenUnknownZone,
    #[error("time zone data is unavailable")]
    MissingTzdata,
    #[error("time zone data revision is invalid")]
    InvalidTzdataRevision,
    #[error("one-off recurrence cannot include a time zone")]
    AmbiguousOneOff,
    #[error("local time could not be classified")]
    UnclassifiedLocalTime,
    #[error("timestamp is outside the supported range")]
    InvalidTimestampRange,
    #[error("paused range is inconsistent")]
    InvalidPausedRange,
    #[error("next-due projection does not match the routine revision")]
    InvalidNextDue,
    #[error("routine revision conflicts with stored history")]
    RevisionConflict,
}

mod weekday_serde {
    use jiff::civil::Weekday;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S>(weekdays: &[Weekday], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        weekdays
            .iter()
            .map(|weekday| weekday.to_monday_one_offset())
            .collect::<Vec<_>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<Weekday>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Vec::<i8>::deserialize(deserializer)?
            .into_iter()
            .map(|offset| Weekday::from_monday_one_offset(offset).map_err(serde::de::Error::custom))
            .collect()
    }
}

impl RoutineDefinition {
    /// Checks definition data that is independent of Store membership and authorization.
    ///
    /// # Errors
    ///
    /// Returns a [`RoutineError`] when the work, recurrence, pause history, or next-due projection is invalid.
    pub fn validate(&self) -> Result<(), RoutineError> {
        if self.work.outcome.trim().is_empty() {
            return Err(RoutineError::EmptyOutcome);
        }
        if self.work.done_condition.trim().is_empty() {
            return Err(RoutineError::EmptyDoneCondition);
        }
        match &self.recurrence {
            Recurrence::OneOff { .. } => {}
            Recurrence::Daily { at_local, zone } => {
                validate_local_time(*at_local, zone)?;
            }
            Recurrence::Weekly {
                weekdays,
                at_local,
                zone,
            } => {
                validate_local_time(*at_local, zone)?;
                if weekdays.is_empty() {
                    return Err(RoutineError::EmptyWeekdays);
                }
                let unique: HashSet<_> = weekdays.iter().copied().collect();
                if unique.len() != weekdays.len() {
                    return Err(RoutineError::DuplicateWeekday);
                }
                if weekdays
                    .windows(2)
                    .any(|pair| weekday_order(pair[0]) >= weekday_order(pair[1]))
                {
                    return Err(RoutineError::NonCanonicalWeekdays);
                }
            }
        }
        for range in &self.paused_ranges {
            range.validate()?;
        }
        if self
            .next_due
            .as_ref()
            .is_some_and(|next_due| next_due.nominal.routine_revision() != (self.id, self.revision))
        {
            return Err(RoutineError::InvalidNextDue);
        }
        Ok(())
    }
}

fn weekday_order(weekday: jiff::civil::Weekday) -> u8 {
    match weekday {
        jiff::civil::Weekday::Monday => 1,
        jiff::civil::Weekday::Tuesday => 2,
        jiff::civil::Weekday::Wednesday => 3,
        jiff::civil::Weekday::Thursday => 4,
        jiff::civil::Weekday::Friday => 5,
        jiff::civil::Weekday::Saturday => 6,
        jiff::civil::Weekday::Sunday => 7,
    }
}

fn validate_local_time(
    at_local: jiff::civil::Time,
    zone: &ValidatedZone,
) -> Result<(), RoutineError> {
    if at_local.hour() > 23 || at_local.minute() > 59 || at_local.second() > 59 {
        return Err(RoutineError::InvalidCivilTime);
    }
    if zone.tzdata_revision != IANA_TZDATA_REVISION {
        return Err(RoutineError::InvalidTzdataRevision);
    }
    Ok(())
}

impl PausedRange {
    /// Checks pause bounds and the optional nominal range recorded during the pause.
    ///
    /// # Errors
    ///
    /// Returns [`RoutineError::InvalidPausedRange`] when pause timestamps or nominal bounds are inconsistent.
    pub fn validate(&self) -> Result<(), RoutineError> {
        if self
            .resumed_at
            .is_some_and(|resumed| resumed < self.paused_at)
            || self.first.is_some() != self.last.is_some()
            || (self.skipped_count == 0 && self.first.is_some())
            || (self.skipped_count > 0 && self.first.is_none())
        {
            return Err(RoutineError::InvalidPausedRange);
        }
        if let (Some(first), Some(last)) = (&self.first, &self.last) {
            super::NominalRange {
                first: first.clone(),
                last: last.clone(),
            }
            .validate()
            .map_err(|_| RoutineError::InvalidPausedRange)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_pause_is_valid_and_reversed_pause_interval_is_rejected() {
        let pause = PausedRange {
            paused_at: Timestamp::now(),
            resumed_at: None,
            first: None,
            last: None,
            skipped_count: 0,
        };
        assert!(pause.validate().is_ok());

        let invalid = PausedRange {
            resumed_at: Some(Timestamp::from_utc(
                pause.paused_at.as_utc() - chrono::Duration::seconds(1),
            )),
            ..pause
        };
        assert_eq!(invalid.validate(), Err(RoutineError::InvalidPausedRange));
    }

    #[test]
    fn unknown_zone_sentinel_is_rejected_before_database_lookup() {
        assert_eq!(
            ValidatedZone::parse("Etc/Unknown"),
            Err(RoutineError::ForbiddenUnknownZone)
        );
        assert_eq!(ValidatedZone::parse(" "), Err(RoutineError::InvalidZone));
    }

    #[test]
    fn validated_zone_round_trips_with_the_pinned_revision() {
        let zone = ValidatedZone::parse("America/Los_Angeles").unwrap();
        let encoded = serde_json::to_string(&zone).unwrap();
        let decoded: ValidatedZone = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, zone);
        assert_eq!(decoded.tzdata_revision(), IANA_TZDATA_REVISION);

        let stale_revision = encoded.replace(IANA_TZDATA_REVISION, "2025b");
        assert!(serde_json::from_str::<ValidatedZone>(&stale_revision).is_err());
    }

    #[test]
    fn weekly_recurrence_requires_sorted_unique_weekdays() {
        let zone = ValidatedZone::parse("America/Los_Angeles").unwrap();
        let scope = Scope::new(crate::ProjectId::new(), None, None).unwrap();
        let definition = RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope,
            target: crate::SeatId::new(),
            work: PinnedRoutineWork {
                outcome: "summary ready".to_owned(),
                done_condition: "summary exists".to_owned(),
                payload: ArtifactRef {
                    path: crate::ProjectRelativePath::new("plans/weekly.md").unwrap(),
                    content_hash: crate::ContentHash::sha256(b"plan"),
                    media_type: Some("text/markdown".to_owned()),
                },
                source_revision: SourceRevision::new(
                    crate::ProjectRelativePath::new("plans/weekly.md").unwrap(),
                    crate::ContentHash::sha256(b"plan"),
                ),
            },
            recurrence: Recurrence::Weekly {
                weekdays: vec![
                    jiff::civil::Weekday::Monday,
                    jiff::civil::Weekday::Wednesday,
                ],
                at_local: jiff::civil::time(9, 30, 0, 0),
                zone: zone.clone(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        assert!(definition.validate().is_ok());

        let mut duplicate = definition.clone();
        duplicate.recurrence = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Monday, jiff::civil::Weekday::Monday],
            at_local: jiff::civil::time(9, 30, 0, 0),
            zone: zone.clone(),
        };
        assert_eq!(duplicate.validate(), Err(RoutineError::DuplicateWeekday));

        let mut unsorted = definition;
        unsorted.recurrence = Recurrence::Weekly {
            weekdays: vec![
                jiff::civil::Weekday::Wednesday,
                jiff::civil::Weekday::Monday,
            ],
            at_local: jiff::civil::time(9, 30, 0, 0),
            zone,
        };
        assert_eq!(unsorted.validate(), Err(RoutineError::NonCanonicalWeekdays));
    }

    #[test]
    fn weekly_weekdays_round_trip_as_iso_numbers_and_reject_invalid_offsets() {
        let recurrence = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Monday, jiff::civil::Weekday::Sunday],
            at_local: jiff::civil::time(9, 30, 0, 0),
            zone: ValidatedZone::parse("America/Los_Angeles").unwrap(),
        };
        let mut encoded = serde_json::to_value(&recurrence).unwrap();
        assert_eq!(encoded["schedule"]["weekdays"], serde_json::json!([1, 7]));
        assert_eq!(
            serde_json::from_value::<Recurrence>(encoded.clone()).unwrap(),
            recurrence
        );

        encoded["schedule"]["weekdays"] = serde_json::json!([0]);
        assert!(serde_json::from_value::<Recurrence>(encoded.clone()).is_err());
        encoded["schedule"]["weekdays"] = serde_json::json!([8]);
        assert!(serde_json::from_value::<Recurrence>(encoded).is_err());
    }

    #[test]
    fn routine_keeps_independent_work_pins_and_validates_next_due_identity() {
        let routine_id = RoutineId::new();
        let path = crate::ProjectRelativePath::new("plans/daily.md").unwrap();
        let payload_hash = crate::ContentHash::sha256(b"payload");
        let scope = Scope::new(crate::ProjectId::new(), None, None).unwrap();
        let mut definition = RoutineDefinition {
            id: routine_id,
            revision: RoutineRevision::FIRST,
            scope,
            target: crate::SeatId::new(),
            work: PinnedRoutineWork {
                outcome: "daily summary ready".to_owned(),
                done_condition: "summary artifact exists".to_owned(),
                payload: ArtifactRef {
                    path: path.clone(),
                    content_hash: payload_hash.clone(),
                    media_type: Some("text/markdown".to_owned()),
                },
                source_revision: SourceRevision::new(
                    crate::ProjectRelativePath::new("sources/brief.md").unwrap(),
                    crate::ContentHash::sha256(b"different source"),
                ),
            },
            recurrence: Recurrence::OneOff {
                at: Timestamp::now(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        assert!(definition.validate().is_ok());
        definition.next_due = Some(NextDue {
            nominal: NominalScheduledOccurrenceKey::OneOff {
                routine: RoutineId::new(),
                revision: RoutineRevision::FIRST,
                at: Timestamp::now(),
            },
            resolved_at: None,
        });
        assert_eq!(definition.validate(), Err(RoutineError::InvalidNextDue));
    }
}
