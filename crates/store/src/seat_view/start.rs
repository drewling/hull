use super::{
    DeliveryPolicy, EnsureNativeSeatInput, EnsureNativeSeatReceipt, MAX_SEAT_VIEW_LIMIT, ProjectId,
    RunId, SeatAttention, SeatId, Store, StoreError, StoredNativeSeatReceipt, Timestamp,
    Transaction, TransactionBehavior, ViewAvailability, create_native_assistant,
    ensure_project_active, params, parse_id, parse_policy, parse_seat_lifecycle_state,
    payload_hash, replay_receipt, run_projection, save_receipt,
};
use hull_core::SeatLifecycleState;
use rusqlite::OptionalExtension;

#[derive(Clone, Debug)]
struct StartRoster {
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
    /// Returns an error for an unavailable roster, an ineligible explicit seat, a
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
            crate::ensure_no_project_human_control(&transaction, input.project, Timestamp::now())?;

            let roster = start_roster_in_transaction(&transaction, input.project)?;
            let selected = select_seat_for_start(&roster.seats, input.explicitly_selected)?;
            let (seat, created, cursor) = if let Some(seat) = selected {
                (seat, false, None)
            } else {
                if !can_provision_native_seat(&roster.seats) {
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
    Ok(StartRoster { seats })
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
    let desired_policy = policy.as_deref().map(parse_policy).transpose()?;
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
            let policy_rank = match seat.desired_policy {
                Some(DeliveryPolicy::Automatic) => 0,
                Some(DeliveryPolicy::Paused) => 1,
                None => 2,
            };
            let lifecycle_rank = match seat.lifecycle {
                Some(SeatLifecycleState::Awake | SeatLifecycleState::IdlePending) => 0,
                Some(SeatLifecycleState::Dormant) => 1,
                None => 2,
            };
            (policy_rank, lifecycle_rank, seat.seat)
        })
        .map(|seat| seat.seat))
}

fn seat_is_start_eligible(seat: &StartSeat) -> bool {
    matches!(
        seat.attention,
        SeatAttention::None
            | SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::Failed
            }
    ) && matches!(&seat.current_run, ViewAvailability::Available(None))
        && matches!(
            seat.desired_policy,
            Some(DeliveryPolicy::Automatic | DeliveryPolicy::Paused)
        )
        && matches!(
            seat.lifecycle,
            Some(
                SeatLifecycleState::Awake
                    | SeatLifecycleState::IdlePending
                    | SeatLifecycleState::Dormant
            ) | None
        )
}

fn can_provision_native_seat(seats: &[StartSeat]) -> bool {
    if seats.is_empty() {
        return true;
    }
    seats.iter().all(|seat| {
        seat.attention == SeatAttention::None
            && matches!(&seat.current_run, ViewAvailability::Available(Some(_)))
            && seat.desired_policy == Some(DeliveryPolicy::Automatic)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::CommandId;
    use rusqlite::Connection;
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread,
        time::Duration,
    };
    use tempfile::TempDir;

    struct BusyGate {
        entered: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
        released: AtomicBool,
    }

    static BUSY_GATE: Mutex<Option<BusyGate>> = Mutex::new(None);

    fn pause_on_first_busy(_retry_count: i32) -> bool {
        let gate = BUSY_GATE.lock().unwrap();
        let gate = gate.as_ref().expect("busy gate installed");
        if gate.released.load(Ordering::Acquire) {
            return true;
        }
        let _ = gate.entered.send(());
        if gate.resume.recv().is_err() {
            return false;
        }
        gate.released.store(true, Ordering::Release);
        true
    }

    #[test]
    fn start_uses_roster_committed_while_immediate_transaction_waits_and_replays_receipt() {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Start transaction race")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Existing", "assistant")
            .unwrap();

        let writer = Connection::open(&database).unwrap();
        writer
            .execute(
                "UPDATE seat_delivery_controls SET desired_policy=NULL WHERE project_id=?1 AND seat_id=?2",
                params![project.to_string(), seat.to_string()],
            )
            .unwrap();
        let mut writer = writer;
        let transaction = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let changed = transaction
            .execute(
                "UPDATE seat_delivery_controls SET desired_policy='automatic' WHERE project_id=?1 AND seat_id=?2",
                params![project.to_string(), seat.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        *BUSY_GATE.lock().unwrap() = Some(BusyGate {
            entered: entered_tx,
            resume: resume_rx,
            released: AtomicBool::new(false),
        });
        store
            .inner
            .connection
            .lock()
            .unwrap()
            .busy_handler(Some(pause_on_first_busy))
            .unwrap();

        let command_id = CommandId::new();
        let candidate = SeatId::new();
        let input = EnsureNativeSeatInput {
            command_id,
            project,
            candidate,
            explicitly_selected: None,
        };
        let start_store = store.clone();
        let start = thread::spawn(move || start_store.ensure_native_seat_for_start(input));

        // The callback fires only after SQLite reports this Store connection is blocked by the
        // writer's IMMEDIATE transaction. Commit the changed policy before allowing it to retry.
        let reached_busy_handler = entered_rx.recv_timeout(Duration::from_secs(5)).is_ok();
        let commit = transaction.commit();
        let _ = resume_tx.send(());
        let receipt = start.join().unwrap().unwrap();
        commit.unwrap();
        assert!(
            reached_busy_handler,
            "Store did not reach SQLite writer contention"
        );

        assert_eq!(receipt.command_id, command_id);
        assert_eq!(receipt.seat, seat);
        assert!(!receipt.created);
        assert_eq!(
            store.seat_view_snapshot(project, 100).unwrap().seats.len(),
            1
        );

        let changed = Connection::open(&database)
            .unwrap()
            .execute(
                "UPDATE seat_delivery_controls SET desired_policy=NULL WHERE project_id=?1 AND seat_id=?2",
                params![project.to_string(), seat.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let replayed = store
            .ensure_native_seat_for_start(EnsureNativeSeatInput {
                command_id,
                project,
                candidate,
                explicitly_selected: None,
            })
            .unwrap();
        assert_eq!(replayed, receipt);
        assert_eq!(
            store.seat_view_snapshot(project, 100).unwrap().seats.len(),
            1
        );
        *BUSY_GATE.lock().unwrap() = None;
    }

    #[test]
    fn active_human_control_blocks_start_before_selecting_a_seat() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Human control blocks start")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Controlled", "assistant")
            .unwrap();
        store
            .with_connection(|connection| {
                connection.execute(
                    "INSERT INTO human_control_state(project_id,seat_id,generation,control_revision,expires_at)
                     VALUES(?1,?2,1,1,?3)",
                    params![
                        project.to_string(),
                        seat.to_string(),
                        (chrono::Utc::now() + chrono::Duration::minutes(5)).to_rfc3339(),
                    ],
                )?;
                Ok(())
            })
            .unwrap();

        let result = store.ensure_native_seat_for_start(EnsureNativeSeatInput {
            command_id: CommandId::new(),
            project,
            candidate: SeatId::new(),
            explicitly_selected: Some(seat),
        });

        assert!(matches!(result, Err(StoreError::HumanControlActive)));
    }

    #[test]
    fn paused_idle_seat_can_be_selected_for_new_work() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Paused seat accepts queued work")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Paused", "assistant")
            .unwrap();
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE seat_delivery_controls SET desired_policy='paused' WHERE project_id=?1 AND seat_id=?2",
                    params![project.to_string(), seat.to_string()],
                )?;
                Ok(())
            })
            .unwrap();

        let receipt = store
            .ensure_native_seat_for_start(EnsureNativeSeatInput {
                command_id: CommandId::new(),
                project,
                candidate: SeatId::new(),
                explicitly_selected: None,
            })
            .unwrap();

        assert_eq!(receipt.seat, seat);
        assert!(!receipt.created);
    }
}
