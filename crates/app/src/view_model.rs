use crate::format::relative_age;
use hull_core::{
    AttentionReason, ExecutionState, LastActivity, SeatAttention, SeatView, SeatViewSnapshot,
    Timestamp,
};
use std::collections::HashMap;

#[cfg(test)]
mod test_support;
#[cfg(test)]
pub(crate) use test_support::{CaptureState, fixture_snapshot};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppSeatStatus {
    Running,
    Waiting,
    Idle,
    Failed,
    Stale,
    Unknown,
}

impl AppSeatStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Waiting => "Waiting",
            Self::Idle => "Idle",
            Self::Failed => "Failed",
            Self::Stale => "Stale",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct SeatRoster {
    pub project_name: Option<String>,
    pub availability: RosterAvailability,
    pub seats: Vec<SeatView>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RosterAvailability {
    Loading,
    Available,
    Unavailable,
}

impl SeatRoster {
    pub fn loading(project_name: String) -> Self {
        Self {
            project_name: Some(project_name),
            availability: RosterAvailability::Loading,
            seats: Vec::new(),
        }
    }

    pub fn load_error(project_name: String) -> Self {
        Self {
            project_name: Some(project_name),
            availability: RosterAvailability::Unavailable,
            seats: Vec::new(),
        }
    }

    pub fn from_runtime(project_name: String, snapshot: SeatViewSnapshot) -> Self {
        let availability = if snapshot.availability.is_ok() {
            RosterAvailability::Available
        } else {
            RosterAvailability::Unavailable
        };
        Self {
            project_name: Some(project_name),
            availability,
            seats: if availability == RosterAvailability::Available {
                snapshot.seats
            } else {
                Vec::new()
            },
        }
    }
}

pub(crate) fn pod_labels(seats: &[SeatView]) -> HashMap<hull_core::PodId, String> {
    let mut labels = HashMap::new();
    for seat in seats {
        if let Ok(Some(pod)) = seat.pod {
            let next = format!("Pod {}", labels.len() + 1);
            labels.entry(pod).or_insert(next);
        }
    }
    labels
}

pub(crate) fn app_seat_status_for_view(seat: &SeatView) -> AppSeatStatus {
    match seat.attention {
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Waiting | AttentionReason::Blocked,
        } => AppSeatStatus::Waiting,
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Failed,
        } => AppSeatStatus::Failed,
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Stale,
        } => AppSeatStatus::Stale,
        SeatAttention::Unknown | SeatAttention::None
            if seat.last_activity == LastActivity::NeverActive
                && !matches!(seat.current_run, Ok(Some(_)))
                && seat.execution != ExecutionState::Running =>
        {
            AppSeatStatus::Idle
        }
        SeatAttention::Unknown => AppSeatStatus::Unknown,
        SeatAttention::None if seat.execution == ExecutionState::Running => AppSeatStatus::Running,
        SeatAttention::None => match (&seat.current_run, &seat.current_task) {
            (Ok(None), Ok(None)) => AppSeatStatus::Idle,
            _ => AppSeatStatus::Unknown,
        },
    }
}

pub(crate) fn format_last_activity(
    activity: LastActivity,
    observed_at: Timestamp,
) -> (String, String) {
    match activity {
        LastActivity::NeverActive => ("Not started".to_owned(), "Never active".to_owned()),
        LastActivity::At(at) => {
            let age = relative_age(observed_at.as_utc().duration_since(at.as_utc()).as_secs());
            let detail = format!("Last active {}", at.as_utc().strftime("%Y-%m-%d %H:%M UTC"));
            (age, detail)
        }
        LastActivity::Unknown => (String::new(), "Activity time unavailable".to_owned()),
    }
}
