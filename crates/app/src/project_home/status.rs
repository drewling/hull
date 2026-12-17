use super::{ProjectHomeModel, ProjectHomeSeat, ProjectHomeSection};
use crate::view_model::{AppSeatStatus, app_seat_status_for_view};

/// Project-home status combines the seat projection with known work awaiting admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectSeatStatus {
    Running,
    Queued,
    Waiting,
    Failed,
    Interrupted,
    Idle,
    Unknown,
}

impl ProjectHomeModel {
    pub(crate) fn seat_status(&self, seat: &ProjectHomeSeat) -> ProjectSeatStatus {
        let status = app_seat_status_for_view(&seat.view);
        match status {
            AppSeatStatus::Running => return ProjectSeatStatus::Running,
            AppSeatStatus::Waiting => return ProjectSeatStatus::Waiting,
            AppSeatStatus::Failed | AppSeatStatus::ModelUnavailable => {
                return ProjectSeatStatus::Failed;
            }
            AppSeatStatus::Stale => return ProjectSeatStatus::Interrupted,
            AppSeatStatus::Idle | AppSeatStatus::Unknown => {}
        }
        let ProjectHomeSection::Ready(work) = &self.active_work else {
            return ProjectSeatStatus::Unknown;
        };
        if work.items.iter().any(|item| {
            item.pending_obligations.as_ref().is_ok_and(|pending| {
                pending.count > 0 && pending.owner_seat_ids.contains(&seat.view.seat)
            })
        }) {
            return ProjectSeatStatus::Queued;
        }
        if status == AppSeatStatus::Unknown
            || work.has_more
            || work
                .items
                .iter()
                .any(|item| item.pending_obligations.is_err())
        {
            return ProjectSeatStatus::Unknown;
        }
        ProjectSeatStatus::Idle
    }
}
