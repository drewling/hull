use super::{RosterAvailability, SeatRoster};
use hull_core::{
    AttentionReason, ExecutionState, LastActivity, PodId, ProjectId, SeatAttention, SeatId,
    SeatView, Timestamp, UsageSubject, UsageTotals, ViewError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CaptureState {
    NoProject,
    Loading,
    LoadError,
    NoSeats,
    Populated,
}

pub(crate) fn fixture_snapshot(state: CaptureState) -> SeatRoster {
    SeatRoster {
        availability: match state {
            CaptureState::Loading => RosterAvailability::Loading,
            CaptureState::LoadError => RosterAvailability::Unavailable,
            _ => RosterAvailability::Available,
        },
        project_name: (state != CaptureState::NoProject).then(|| "Atlas".to_owned()),
        seats: if state == CaptureState::Populated {
            realistic_fixture_seats()
        } else {
            Vec::new()
        },
    }
}

fn realistic_fixture_seats() -> Vec<SeatView> {
    use AttentionReason::{Failed, Stale, Waiting};
    let project = ProjectId::from_uuid(uuid::Uuid::from_u128(100));
    [
        ("lead", Some(1), true, None, 12),
        ("architect", Some(2), false, None, 1080),
        ("researcher", Some(2), true, None, 40),
        ("designer", Some(2), false, Some(Waiting), 180),
        ("impl", Some(3), true, None, 4),
        ("impl-2", Some(3), false, Some(Failed), 420),
        ("qa", Some(3), true, None, 60),
        ("impl", Some(4), false, None, 120),
        ("reviewer", Some(5), false, None, 3600),
        (
            "provider-smoke-20261021-a3f9",
            None,
            false,
            Some(Stale),
            10800,
        ),
        ("docs-writer", None, false, None, 172800),
        ("release-notes", None, true, None, 22),
    ]
    .into_iter()
    .zip(1_u128..)
    .map(|((name, pod, running, attention, age), index)| {
        let seat = SeatId::from_uuid(uuid::Uuid::from_u128(index));
        SeatView {
            project,
            seat,
            pod: Ok(pod.map(|id| PodId::from_uuid(uuid::Uuid::from_u128(id)))),
            display_name: name.to_owned(),
            execution: if running {
                ExecutionState::Running
            } else {
                ExecutionState::Idle
            },
            attention: attention.map_or(SeatAttention::None, |reason| {
                SeatAttention::NeedsAttention { reason }
            }),
            current_task: Ok(None),
            current_run: Ok(None),
            route_label: Err(ViewError::Unknown),
            last_activity: LastActivity::At(
                Timestamp::from_utc(
                    Timestamp::now().as_utc() - jiff::SignedDuration::from_secs(age),
                )
                .unwrap_or_else(Timestamp::now),
            ),
            usage: UsageTotals::empty(UsageSubject::Seat(seat)),
        }
    })
    .collect()
}
