use hull_core::{
    Actor, CommandId, DeliveryPolicy, HeldDeliveryId, HeldDeliveryRetirementReason, ProjectId,
    SeatId, SeatViewSnapshot,
};
use hull_store::{HeldDeliveryCursor, HeldDeliveryInput, HeldDeliveryPage};

use crate::{CommandReceipt, Runtime, RuntimeError};

impl Runtime {
    /// Reads the complete durable project seat view without waking seats.
    ///
    /// Runtime-only control axes remain unknown unless Runtime can observe them directly. The
    /// snapshot and its event cursor come from the same SQLite read transaction.
    ///
    /// # Errors
    /// Returns a Store error when the project is unavailable or its complete roster exceeds the
    /// requested bound.
    pub async fn seat_view_snapshot(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<SeatViewSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.seat_view_snapshot(project, limit))
            .await
    }

    /// Reads one bounded page of currently held deliveries for a project seat.
    ///
    /// Retired deliveries are retained in the event history, not returned in this page. Reading
    /// does not wake the seat or submit an item.
    ///
    /// # Errors
    /// Returns a Store error for invalid membership, cursor, limit, or persisted data.
    pub async fn held_delivery_page(
        &self,
        project: ProjectId,
        seat: SeatId,
        after: Option<HeldDeliveryCursor>,
        limit: usize,
    ) -> Result<HeldDeliveryPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.held_delivery_page(project, seat, after, limit))
            .await
    }

    /// Changes the desired delivery policy using the caller's expected generation and control
    /// revision. This is a durable preference, not proof that the effective runtime guard changed.
    ///
    /// # Errors
    /// Returns a Store error if membership, generation, revision, or command replay validation
    /// fails.
    pub async fn set_seat_delivery_policy(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_generation: Option<hull_core::Generation>,
        expected_control_revision: u64,
        policy: DeliveryPolicy,
    ) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.set_seat_delivery_policy(
                command_id,
                project,
                seat,
                expected_generation,
                expected_control_revision,
                policy,
            )
        })
        .await
    }

    /// Records metadata for an input that Runtime has elected to hold instead of dispatching.
    /// Payload bytes remain in the immutable artifact referenced by `input`.
    ///
    /// # Errors
    /// Returns a Store error if project membership or the expected control preconditions changed.
    pub async fn record_held_delivery(
        &self,
        command_id: CommandId,
        input: HeldDeliveryInput,
    ) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.record_held_delivery(command_id, input))
            .await
    }

    /// Retires one held delivery with the actual initiating actor and an auditable command.
    /// This does not submit, deliver, or execute the held payload.
    ///
    /// # Errors
    /// Returns a Store error if the delivery is missing, no longer held, or its revision conflicts.
    pub async fn retire_held_delivery(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        delivery: HeldDeliveryId,
        expected_revision: u64,
        actor: Actor,
        reason: HeldDeliveryRetirementReason,
    ) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.retire_held_delivery(
                command_id,
                project,
                seat,
                delivery,
                expected_revision,
                actor,
                reason,
            )
        })
        .await
    }
}
