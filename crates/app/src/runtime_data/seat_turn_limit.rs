//! Seat turn-limit settings run through the shared Runtime driver.

use hull_core::SeatId;
use hull_runtime::SeatTurnLimit;

use super::{ReadAdmission, RuntimeProjectData};

impl RuntimeProjectData {
    pub async fn seat_turn_limit(&self, seat: SeatId) -> Result<Option<SeatTurnLimit>, String> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err("Runtime is busy. Try again shortly.".to_owned()),
            ReadAdmission::Closed => {
                return Err("Runtime stopped. Reopen the project and try again.".to_owned());
            }
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .seat_turn_limit(seat)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Runtime stopped. Reopen the project and try again.".to_owned())?
            .map_err(|error| error.to_string())
    }

    pub async fn set_seat_turn_limit(
        &self,
        seat: SeatId,
        limit: Option<SeatTurnLimit>,
    ) -> Result<Option<SeatTurnLimit>, String> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err("Runtime is busy. Try again shortly.".to_owned()),
            ReadAdmission::Closed => {
                return Err("Runtime stopped. Reopen the project and try again.".to_owned());
            }
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                if let Some(limit) = limit {
                    runtime.set_seat_turn_limit(seat, limit).await?;
                } else {
                    runtime.clear_seat_turn_limit(seat).await?;
                }
                runtime.seat_turn_limit(seat).await
            })
            .await
            .map_err(|_| "Runtime stopped. Reopen the project and try again.".to_owned())?
            .map_err(|error| error.to_string())
    }
}
