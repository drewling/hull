use super::{NominalScheduledOccurrenceKey, RoutineId, RoutineRevision};
use crate::{Scope, SeatId, Timestamp};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

/// Longest routine instruction; even fully escaped it fits the task input each run saves.
const MAX_ROUTINE_INSTRUCTION_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineDefinition {
    pub id: RoutineId,
    pub revision: RoutineRevision,
    pub scope: Scope,
    pub target: SeatId,
    pub work: PinnedRoutineWork,
    pub recurrence: Recurrence,
    /// Scheduled admissions in this interval series. Manual runs and skipped slots do not count.
    pub runs_started: u32,
    pub enabled: bool,
    pub missed_policy: MissedRunPolicy,
    pub paused_ranges: Vec<PausedRange>,
    pub next_due: Option<NextDue>,
    /// Whether the user explicitly asked Hull to deliver each completed occurrence.
    #[serde(default)]
    pub report_requested: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PinnedRoutineWork {
    pub outcome: String,
    pub done_condition: Option<String>,
    /// The text each due task gives its seat, copied into the task when it is created.
    pub instruction: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "schedule", rename_all = "snake_case")]
pub enum Recurrence {
    Interval {
        first: Timestamp,
        hours: u32,
        limit: IntervalLimit,
    },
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
    Monthly {
        day_of_month: u8,
        at_local: jiff::civil::Time,
        zone: ValidatedZone,
    },
}

/// An inclusive deadline or a total number of scheduled runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalLimit {
    Runs(u32),
    Until(Timestamp),
}

impl Recurrence {
    /// First elapsed-hour slot at or after `from`. Duration arithmetic preserves the first
    /// instant's subsecond precision and never shifts the cadence at a clock change.
    #[must_use]
    pub fn interval_slot(&self, from: Timestamp, started: u32) -> Option<Timestamp> {
        let Self::Interval {
            first,
            hours,
            limit,
        } = *self
        else {
            return None;
        };
        let step = i128::from(hours) * 3_600_000_000_000;
        let origin = first.as_utc().as_nanosecond();
        let elapsed = (from.as_utc().as_nanosecond() - origin).max(0);
        let slots = (elapsed + step - 1).checked_div(step)?;
        let at =
            Timestamp::from_utc(jiff::Timestamp::from_nanosecond(origin + slots * step).ok()?)?;
        match limit {
            IntervalLimit::Runs(total) if started >= total => None,
            IntervalLimit::Until(end) if at > end => None,
            _ => Some(at),
        }
    }

    #[must_use]
    pub fn matches_civil_date(&self, date: jiff::civil::Date) -> bool {
        match self {
            Self::OneOff { .. } | Self::Interval { .. } => false,
            Self::Daily { .. } => true,
            Self::Weekly { weekdays, .. } => weekdays.contains(&date.weekday()),
            Self::Monthly { day_of_month, .. } => i16::from(date.day()) == i16::from(*day_of_month),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ValidatedZone {
    name: String,
}

#[derive(Deserialize)]
struct ValidatedZoneRepr {
    name: String,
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
        })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<'de> Deserialize<'de> for ValidatedZone {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let repr = ValidatedZoneRepr::deserialize(deserializer)?;
        Self::parse(&repr.name).map_err(serde::de::Error::custom)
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
    #[error("routine instruction must not be empty")]
    EmptyInstruction,
    #[error("routine instruction is too long")]
    InstructionTooLong,
    #[error("weekly recurrence must select at least one weekday")]
    EmptyWeekdays,
    #[error("choose a positive interval and run count or an end at or after the first run")]
    InvalidInterval,
    #[error("weekly recurrence contains duplicate weekdays")]
    DuplicateWeekday,
    #[error("weekly weekdays are not in canonical order")]
    NonCanonicalWeekdays,
    #[error("monthly recurrence day must be between 1 and 31")]
    InvalidMonthDay,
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
    #[error("paused range is inconsistent")]
    InvalidPausedRange,
    #[error("next-due projection does not match the routine revision")]
    InvalidNextDue,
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
        if self
            .work
            .done_condition
            .as_ref()
            .is_some_and(|condition| condition.trim().is_empty())
        {
            return Err(RoutineError::EmptyDoneCondition);
        }
        if self.work.instruction.trim().is_empty() {
            return Err(RoutineError::EmptyInstruction);
        }
        if self.work.instruction.len() > MAX_ROUTINE_INSTRUCTION_BYTES {
            return Err(RoutineError::InstructionTooLong);
        }
        match &self.recurrence {
            Recurrence::Interval {
                first,
                hours,
                limit,
            } => {
                if (self.enabled && self.next_due.is_none())
                    || *hours == 0
                    || match limit {
                        IntervalLimit::Runs(total) => *total == 0 || self.runs_started > *total,
                        IntervalLimit::Until(end) => end < first,
                    }
                {
                    return Err(RoutineError::InvalidInterval);
                }
            }
            Recurrence::OneOff { .. } => {}
            Recurrence::Daily { at_local, .. } => validate_local_time(*at_local)?,
            Recurrence::Monthly {
                day_of_month,
                at_local,
                ..
            } => {
                if !(1..=31).contains(day_of_month) {
                    return Err(RoutineError::InvalidMonthDay);
                }
                validate_local_time(*at_local)?;
            }
            Recurrence::Weekly {
                weekdays, at_local, ..
            } => {
                validate_local_time(*at_local)?;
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

fn validate_local_time(at_local: jiff::civil::Time) -> Result<(), RoutineError> {
    if at_local.hour() > 23 || at_local.minute() > 59 || at_local.second() > 59 {
        return Err(RoutineError::InvalidCivilTime);
    }
    Ok(())
}

impl PausedRange {
    /// Checks that a pause does not end before it starts.
    ///
    /// # Errors
    ///
    /// Returns [`RoutineError::InvalidPausedRange`] when the routine resumes before it paused.
    pub fn validate(&self) -> Result<(), RoutineError> {
        if self
            .resumed_at
            .is_some_and(|resumed| resumed < self.paused_at)
        {
            return Err(RoutineError::InvalidPausedRange);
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
        };
        assert!(pause.validate().is_ok());

        let invalid = PausedRange {
            resumed_at: Some(
                Timestamp::from_utc(pause.paused_at.as_utc() - jiff::SignedDuration::from_secs(1))
                    .unwrap(),
            ),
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
    fn routine_validation_limits_instruction_size_and_orders_weekdays() {
        let zone = ValidatedZone::parse("America/Los_Angeles").unwrap();
        let scope = Scope::of_project(crate::ProjectId::new());
        let definition = RoutineDefinition {
            runs_started: 0,
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope,
            target: crate::SeatId::new(),
            work: PinnedRoutineWork {
                outcome: "summary ready".to_owned(),
                done_condition: Some("summary exists".to_owned()),
                instruction: "Summarize the week".to_owned(),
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
            report_requested: false,
        };
        assert!(definition.validate().is_ok());

        let mut oversized = definition.clone();
        oversized.work.instruction = "x".repeat(MAX_ROUTINE_INSTRUCTION_BYTES + 1);
        assert_eq!(oversized.validate(), Err(RoutineError::InstructionTooLong));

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
    fn routine_validates_next_due_identity() {
        let routine_id = RoutineId::new();
        let scope = Scope::of_project(crate::ProjectId::new());
        let mut definition = RoutineDefinition {
            runs_started: 0,
            id: routine_id,
            revision: RoutineRevision::FIRST,
            scope,
            target: crate::SeatId::new(),
            work: PinnedRoutineWork {
                outcome: "daily summary ready".to_owned(),
                done_condition: Some("summary artifact exists".to_owned()),
                instruction: "Summarize the day".to_owned(),
            },
            recurrence: Recurrence::OneOff {
                at: Timestamp::now(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
            report_requested: false,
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
