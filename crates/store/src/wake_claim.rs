use super::{
    Actor, AggregateId, CommandId, CommitReceipt, ContentHash, DomainEvent, Generation, OwnerFence,
    OwnerLease, ProjectId, Scope, SeatId, StoreError, TaskId, Timestamp, WakeClaim,
    WakeClaimCommandReceipt, WakeId, append_event, is_unexpired, next_aggregate_version, parse_id,
    save_receipt, set_owner_lease,
};
use rusqlite::{OptionalExtension, Transaction, params};

pub(super) struct ClaimRequest<'a> {
    pub(super) command_id: CommandId,
    pub(super) project: ProjectId,
    pub(super) wake: WakeId,
    pub(super) holder: &'a str,
    pub(super) now: Timestamp,
    pub(super) expires_at: Timestamp,
    pub(super) payload_hash: &'a ContentHash,
}

pub(super) fn claim_in_transaction(
    transaction: &Transaction<'_>,
    request: &ClaimRequest<'_>,
) -> Result<WakeClaim, StoreError> {
    if request.expires_at.as_utc() <= request.now.as_utc() || request.holder.is_empty() {
        return Err(StoreError::StaleFence);
    }

    let (task, seat) = eligible_target(transaction, request.project, request.wake, request.now)?;
    let prior_claim: Option<(String, String, i64, String)> = transaction
        .query_row(
            "SELECT holder,seat_id,generation,expires_at FROM wake_claims WHERE project_id=?1 AND wake_id=?2",
            params![request.project.to_string(), request.wake.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;

    let (claim, prior_claim_existed) = acquire_claim(
        transaction,
        seat,
        request.wake,
        request.holder,
        request.now,
        request.expires_at,
        prior_claim.as_ref(),
    )?;
    persist_claim(transaction, request, task, &claim, prior_claim_existed)?;
    Ok(claim)
}

fn eligible_target(
    transaction: &Transaction<'_>,
    project: ProjectId,
    wake: WakeId,
    now: Timestamp,
) -> Result<(TaskId, SeatId), StoreError> {
    let intent: Option<(String, String)> = transaction
        .query_row(
            "SELECT task_id,target_seat FROM wake_intents WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL
             AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
            params![wake.to_string(), project.to_string(), now.as_utc().to_rfc3339()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((task_text, seat_text)) = intent else {
        return Err(StoreError::WakeNotEligible);
    };
    let task = parse_id::<TaskId>(&task_text)?;
    let seat = parse_id::<SeatId>(&seat_text)?;
    super::seat_view::ensure_project_active(transaction, project)?;
    super::seat_view::ensure_automatic_admission(transaction, project, seat, now)?;

    let assigned_owner: Option<(String, Option<String>)> = transaction
        .query_row(
            "SELECT owner,blocked_reason FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((assigned_owner, blocked_reason)) = assigned_owner {
        if assigned_owner != seat.to_string() {
            return Err(StoreError::WakeNotEligible);
        }
        if blocked_reason.is_some() {
            return Err(StoreError::WorkBlocked);
        }
    } else {
        let queue_less = super::run_state::is_queue_less_execution_task(transaction, task)?;
        let source_run_owner: Option<String> = transaction
            .query_row(
                "SELECT owner_seat FROM runs
                 WHERE task_id=?1 AND source_queue_item_id IS NULL
                 ORDER BY rowid DESC LIMIT 1",
                [task.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let seat_text = seat.to_string();
        if !queue_less || source_run_owner.as_deref() != Some(seat_text.as_str()) {
            return Err(StoreError::WakeNotEligible);
        }
    }
    Ok((task, seat))
}

fn acquire_claim(
    transaction: &Transaction<'_>,
    seat: SeatId,
    wake: WakeId,
    holder: &str,
    now: Timestamp,
    expires_at: Timestamp,
    prior_claim: Option<&(String, String, i64, String)>,
) -> Result<(WakeClaim, bool), StoreError> {
    let generation = if let Some((_claim_holder, claim_seat, generation, expiry)) = prior_claim {
        if is_unexpired(expiry, now.as_utc()) {
            return Err(StoreError::WakeAlreadyClaimed);
        }
        if parse_id::<SeatId>(claim_seat)? != seat {
            return Err(StoreError::MalformedRecord);
        }
        next_generation(transaction, seat, *generation, false, now)?
    } else {
        next_generation(transaction, seat, 0, true, now)?
    };
    set_owner_lease(transaction, seat, holder, expires_at, generation)?;
    let generation = Generation::new(
        u64::try_from(generation)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
    )
    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok((
        WakeClaim {
            lease: OwnerLease {
                fence: OwnerFence::new(seat, generation),
                expires_at,
            },
            wake,
            newly_claimed: prior_claim.is_none(),
        },
        prior_claim.is_some(),
    ))
}

fn next_generation(
    transaction: &Transaction<'_>,
    seat: SeatId,
    prior_generation: i64,
    first_claim: bool,
    now: Timestamp,
) -> Result<i64, StoreError> {
    let current: Option<(i64, String, String)> = transaction
        .query_row(
            "SELECT generation,holder,expires_at FROM owner_leases WHERE seat_id=?1",
            [seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    match current {
        Some((_, _, expiry)) if is_unexpired(&expiry, now.as_utc()) => {
            Err(StoreError::WakeAlreadyClaimed)
        }
        Some((generation, _, _)) => generation.checked_add(1).ok_or(StoreError::StaleFence),
        None if first_claim => Ok(1),
        None => prior_generation
            .checked_add(1)
            .ok_or(StoreError::StaleFence),
    }
}

fn persist_claim(
    transaction: &Transaction<'_>,
    request: &ClaimRequest<'_>,
    task: TaskId,
    claim: &WakeClaim,
    prior_claim_existed: bool,
) -> Result<(), StoreError> {
    let seat = claim.lease.fence.seat;
    let generation = i64::try_from(claim.lease.fence.generation.get())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    persist_wake_claim(
        transaction,
        request,
        claim,
        seat,
        generation,
        prior_claim_existed,
    )?;

    let scope = Scope::new(request.project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let cursor = append_event(
        transaction,
        &scope,
        AggregateId::Seat(seat),
        next_aggregate_version(transaction, "seat", &seat.to_string())?,
        request.command_id,
        Actor::System,
        DomainEvent::OwnershipGenerationChanged {
            seat,
            generation: claim.lease.fence.generation,
        },
    )?;
    let receipt = WakeClaimCommandReceipt {
        command_id: request.command_id,
        claim: claim.clone(),
        commit: CommitReceipt {
            command_id: request.command_id,
            first_cursor: Some(cursor),
            last_cursor: Some(cursor),
            task: Some(task),
            queue_item: None,
        },
    };
    save_receipt(transaction, request.payload_hash, &receipt)
}

fn persist_wake_claim(
    transaction: &Transaction<'_>,
    request: &ClaimRequest<'_>,
    claim: &WakeClaim,
    seat: SeatId,
    generation: i64,
    prior_claim_existed: bool,
) -> Result<(), StoreError> {
    if prior_claim_existed {
        transaction.execute(
            "UPDATE wake_claims SET command_id=?3,holder=?4,generation=?5,expires_at=?6 WHERE project_id=?1 AND wake_id=?2",
            params![request.project.to_string(), claim.wake.to_string(), request.command_id.to_string(), request.holder, generation, request.expires_at.as_utc().to_rfc3339()],
        )?;
    } else {
        transaction.execute(
            "INSERT INTO wake_claims(project_id,wake_id,command_id,seat_id,holder,generation,expires_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![request.project.to_string(), claim.wake.to_string(), request.command_id.to_string(), seat.to_string(), request.holder, generation, request.expires_at.as_utc().to_rfc3339()],
        )?;
    }
    Ok(())
}
