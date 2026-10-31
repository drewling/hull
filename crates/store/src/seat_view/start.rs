use super::{
    DeliveryPolicy, EnsureNativeSeatInput, EnsureNativeSeatReceipt, EventCursor,
    MAX_SEAT_VIEW_LIMIT, ProjectId, RunId, SeatAttention, SeatId, Store, StoreError,
    StoredNativeSeatReceipt, Timestamp, Transaction, TransactionBehavior, ViewAvailability,
    create_native_assistant, current_event_cursor, ensure_project_active, params, parse_id,
    parse_policy, parse_seat_lifecycle_state, payload_hash, replay_receipt, run_projection,
    save_receipt, timestamp_text,
};
use hull_core::SeatLifecycleState;
use rusqlite::OptionalExtension;

#[derive(Clone, Debug)]
struct StartRoster {
    cursor: EventCursor,
    seats: Vec<StartSeat>,
}

#[derive(Clone, Debug)]
struct StartSeat {
    seat: SeatId,
    lifecycle: Option<SeatLifecycleState>,
    attention: SeatAttention,
    current_run: ViewAvailability<Option<RunId>>,
    desired_policy: Option<DeliveryPolicy>,
}

impl Store {
    /// Reuses an eligible project seat or creates a native assistant when the complete roster is
    /// empty or every seat is known to be running. The request command ID is the idempotency key.
    /// The selected seat is stored in the existing receipt JSON payload and returned on replay.
    ///
    /// # Errors
    /// Returns an error for an unavailable or changed roster, an ineligible explicit seat, a
    /// blocked project policy, a conflicting command receipt, or persistence failure.
    pub fn ensure_native_seat_for_start(
        &self,
        input: EnsureNativeSeatInput,
    ) -> Result<EnsureNativeSeatReceipt, StoreError> {
        let hash = payload_hash(
            "ensure_native_seat_for_start",
            &(input.project, input.candidate, input.explicitly_selected),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<StoredNativeSeatReceipt>(&transaction, input.command_id, &hash)?
            {
                return Ok(EnsureNativeSeatReceipt {
                    command_id: receipt.command_id,
                    seat: receipt.seat,
                    created: receipt.created,
                });
            }
            ensure_project_active(&transaction, input.project)?;

            let roster = start_roster_in_transaction(&transaction, input.project)?;
            if roster.cursor != input.expected_cursor {
                return Err(StoreError::RevisionConflict);
            }
            let selected = select_seat_for_start(&roster.seats, input.explicitly_selected)?;
            let (seat, created, cursor) = if let Some(seat) = selected {
                (seat, false, None)
            } else {
                if !can_provision_native_seat(&transaction, input.project, &roster.seats)? {
                    return Err(StoreError::LifecycleBlocked);
                }
                create_native_assistant(
                    &transaction,
                    input.project,
                    input.candidate,
                    input.command_id,
                )?
            };
            let stored = StoredNativeSeatReceipt {
                command_id: input.command_id,
                first_cursor: cursor,
                last_cursor: cursor,
                task: None,
                queue_item: None,
                seat,
                created,
            };
            save_receipt(&transaction, &hash, &stored)?;
            transaction.commit()?;
            Ok(EnsureNativeSeatReceipt {
                command_id: input.command_id,
                seat,
                created,
            })
        })
    }
}

fn start_roster_in_transaction(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<StartRoster, StoreError> {
    let cursor = current_event_cursor(transaction, project)?;
    let count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM seats WHERE project_id=?1",
        [project.to_string()],
        |row| row.get(0),
    )?;
    let seat_count = usize::try_from(count)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if seat_count > MAX_SEAT_VIEW_LIMIT {
        return Err(StoreError::LimitExceeded);
    }

    let mut statement =
        transaction.prepare("SELECT id FROM seats WHERE project_id=?1 ORDER BY created_at,id")?;
    let rows = statement.query_map([project.to_string()], |row| row.get::<_, String>(0))?;
    let mut seats = Vec::with_capacity(seat_count);
    for row in rows {
        let seat = parse_id::<SeatId>(&row?)?;
        seats.push(project_start_seat(transaction, project, seat)?);
    }
    Ok(StartRoster { cursor, seats })
}

fn project_start_seat(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<StartSeat, StoreError> {
    let lifecycle: Option<String> = transaction
        .query_row(
            "SELECT state FROM seat_lifecycle WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let lifecycle = lifecycle
        .map(|state| parse_seat_lifecycle_state(&state))
        .transpose()?;
    let (attention, current_run, _, _) = run_projection(transaction, project, seat)?;
    let policy: Option<String> = transaction
        .query_row(
            "SELECT desired_policy FROM seat_delivery_controls WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let desired_policy = policy
        .as_deref()
        .map(parse_policy)
        .transpose()?
        .or(Some(DeliveryPolicy::Automatic));
    Ok(StartSeat {
        seat,
        lifecycle,
        attention,
        current_run,
        desired_policy,
    })
}

fn select_seat_for_start(
    seats: &[StartSeat],
    explicitly_selected: Option<SeatId>,
) -> Result<Option<SeatId>, StoreError> {
    if let Some(seat_id) = explicitly_selected {
        return seats
            .iter()
            .find(|seat| seat.seat == seat_id && seat_is_start_eligible(seat))
            .map(|seat| Some(seat.seat))
            .ok_or(StoreError::LifecycleBlocked);
    }
    Ok(seats
        .iter()
        .filter(|seat| seat_is_start_eligible(seat))
        .min_by_key(|seat| {
            let lifecycle_rank = match seat.lifecycle {
                Some(SeatLifecycleState::Awake | SeatLifecycleState::IdlePending) => 0,
                Some(SeatLifecycleState::Dormant) => 1,
                None => 2,
            };
            (lifecycle_rank, seat.seat)
        })
        .map(|seat| seat.seat))
}

fn seat_is_start_eligible(seat: &StartSeat) -> bool {
    seat.attention == SeatAttention::None
        && matches!(&seat.current_run, ViewAvailability::Available(None))
        && seat.desired_policy == Some(DeliveryPolicy::Automatic)
        && matches!(
            seat.lifecycle,
            Some(
                SeatLifecycleState::Awake
                    | SeatLifecycleState::IdlePending
                    | SeatLifecycleState::Dormant
            ) | None
        )
}

fn can_provision_native_seat(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seats: &[StartSeat],
) -> Result<bool, StoreError> {
    if seats.is_empty() {
        return Ok(!project_has_active_human_control(transaction, project)?);
    }
    let all_known_busy = seats.iter().all(|seat| {
        seat.attention == SeatAttention::None
            && matches!(&seat.current_run, ViewAvailability::Available(Some(_)))
            && seat.desired_policy == Some(DeliveryPolicy::Automatic)
    });
    Ok(all_known_busy && !project_has_active_human_control(transaction, project)?)
}

fn project_has_active_human_control(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<bool, StoreError> {
    let now = timestamp_text(Timestamp::now());
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM human_control_leases WHERE project_id=?1 AND expires_at>?2)",
            params![project.to_string(), now],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}
