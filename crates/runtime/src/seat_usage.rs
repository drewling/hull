//! Local recorded-usage inspection through the tracked Store worker boundary.

use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, SeatId};
pub use hull_store::{SeatUsageCursor, SeatUsagePage};

impl Runtime {
    /// Reads one bounded page without contacting a provider or reading credentials.
    ///
    /// # Errors
    /// Returns shutdown, authorization, stale continuation or storage errors.
    pub async fn seat_usage_page(
        &self,
        project: ProjectId,
        seat: SeatId,
        after: Option<SeatUsageCursor>,
        limit: usize,
    ) -> Result<SeatUsagePage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.seat_usage_page(project, seat, after.as_ref(), limit))
            .await
    }
}
