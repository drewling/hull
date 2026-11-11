use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! opaque_id {
    ($($name:ident),+ $(,)?) => {$ (
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            #[expect(clippy::new_without_default, reason = "Defaulting an identity hides allocation at call sites.")]
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            #[must_use]
            pub const fn from_uuid(value: Uuid) -> Self {
                Self(value)
            }

            #[must_use]
            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }
    )+ };
}

macro_rules! revision {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub struct $name(std::num::NonZeroU64);

        impl $name {
            pub const FIRST: Self = Self(std::num::NonZeroU64::MIN);

            /// Creates a revision from a positive integer.
            ///
            /// # Errors
            ///
            /// Returns [`$crate::InvalidRevision`] when `value` is zero.
            pub fn new(value: u64) -> Result<Self, $crate::InvalidRevision> {
                std::num::NonZeroU64::new(value)
                    .map(Self)
                    .ok_or($crate::InvalidRevision)
            }

            #[must_use]
            pub const fn get(self) -> u64 {
                self.0.get()
            }

            #[must_use]
            pub fn next(self) -> Option<Self> {
                self.get()
                    .checked_add(1)
                    .and_then(std::num::NonZeroU64::new)
                    .map(Self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let value = u64::deserialize(deserializer)?;
                Self::new(value).map_err(serde::de::Error::custom)
            }
        }
    };
}

pub(crate) use revision;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("revision must be greater than zero")]
pub struct InvalidRevision;

opaque_id!(
    ProjectId,
    MissionId,
    SliceId,
    SeatId,
    PodId,
    TaskId,
    QueueItemId,
    RunId,
    CommandId,
    EventId,
    ToolCallId,
    MessageId,
    WakeId,
    DecisionId,
    DecisionOptionId,
    RoutineId,
    OccurrenceId,
    ModelSourceId,
    EvidenceEpisodeId,
    UserModelId,
    UserModelRevisionId,
    AwayIntervalId,
    TodoItemId,
);

/// Which provider attempt of a run is current: 1 at admission, then one more for each fallback
/// route or restart of an interrupted run.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AttemptId(std::num::NonZeroU32);

impl AttemptId {
    pub const FIRST: Self = Self(std::num::NonZeroU32::MIN);

    #[must_use]
    pub fn from_number(number: u32) -> Option<Self> {
        std::num::NonZeroU32::new(number).map(Self)
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    #[must_use]
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

impl fmt::Display for AttemptId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl SeatId {
    /// Stable identity reserved for the project-free Hull lead seat.
    ///
    /// Store authorization checks this exact ID. It is never resolved from a name, selected
    /// project, caller-provided scope, or a list of persisted seats.
    pub const HULL_LEAD: Self =
        Self::from_uuid(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001));
}

/// An opaque tool-call identifier assigned by a provider and scoped to its attempt and route.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ProviderCallId(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("provider call ID must not be empty")]
pub struct InvalidProviderCallId;

impl ProviderCallId {
    /// Preserves a provider's call identifier without interpreting or normalizing it.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidProviderCallId`] when the identifier is empty.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidProviderCallId> {
        let value = value.into();
        if value.is_empty() {
            return Err(InvalidProviderCallId);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderCallId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ProviderCallId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct EventCursor(u64);

impl EventCursor {
    pub const ZERO: Self = Self(0);

    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    #[must_use]
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

// The first instant whose fixed-width year preserves chronological text ordering.
const EARLIEST_TIMESTAMP: jiff::Timestamp = jiff::Timestamp::constant(-62_167_219_200, 0);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Timestamp(jiff::Timestamp);

impl std::fmt::Display for Timestamp {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // SQLite orders persisted timestamps and their cursor values as text.
        write!(formatter, "{:.9}", self.0)
    }
}

impl Serialize for Timestamp {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = jiff::Timestamp::deserialize(deserializer)?;
        Self::from_utc(value)
            .ok_or_else(|| serde::de::Error::custom("timestamps before year zero are unsupported"))
    }
}

impl Timestamp {
    /// Wall-clock time, clamped to the supported range.
    #[must_use]
    pub fn now() -> Self {
        let now = std::time::SystemTime::now();
        let timestamp = jiff::Timestamp::try_from(now).unwrap_or_else(|_| {
            if now < std::time::UNIX_EPOCH {
                EARLIEST_TIMESTAMP
            } else {
                jiff::Timestamp::MAX
            }
        });
        Self(timestamp.max(EARLIEST_TIMESTAMP))
    }

    /// Creation time embedded in a UUIDv7, or `None` for other versions.
    #[must_use]
    pub fn from_uuid_v7(value: Uuid) -> Option<Self> {
        let (seconds, nanos) = value.get_timestamp()?.to_unix();
        let seconds = i64::try_from(seconds).ok()?;
        jiff::Timestamp::new(seconds, nanos.cast_signed())
            .ok()
            .and_then(Self::from_utc)
    }

    /// Rejects negative years, whose textual order differs from chronological order.
    #[must_use]
    pub fn from_utc(value: jiff::Timestamp) -> Option<Self> {
        (value >= EARLIEST_TIMESTAMP).then_some(Self(value))
    }

    #[must_use]
    pub const fn as_utc(self) -> jiff::Timestamp {
        self.0
    }
}
