use super::{
    EnsureNativeSeatInput, EnsureNativeSeatReceipt, SeatId, Store, StoreError,
    StoredNativeSeatReceipt, Timestamp, TransactionBehavior, create_native_assistant,
    ensure_project_active, params, parse_id, payload_hash, replay_receipt, save_receipt,
};
use rusqlite::OptionalExtension;

impl Store {
    /// Reuses the first project seat without an active run, or creates a native assistant.
    /// Explicit selection is restricted to the requested seat. The request command ID is the
    /// idempotency key, and the chosen seat remains in the receipt for replay.
    ///
    /// # Errors
    /// Returns an error for an archived project, active human control, an explicit seat that is
    /// missing or already running, a conflicting command receipt, or persistence failure.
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

            let selected: Option<SeatId> = transaction
                .query_row(
                    "SELECT id FROM seats
                     WHERE project_id=?1
                       AND (?2 IS NULL OR id=?2)
                       AND NOT EXISTS (
                           SELECT 1 FROM runs
                           WHERE project_id=?1 AND owner_seat=seats.id AND state='running'
                       )
                     ORDER BY created_at,id
                     LIMIT 1",
                    params![
                        input.project.to_string(),
                        input.explicitly_selected.map(|seat| seat.to_string()),
                    ],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|seat| parse_id::<SeatId>(&seat))
                .transpose()?;
            if input.explicitly_selected.is_some() && selected.is_none() {
                return Err(StoreError::LifecycleBlocked);
            }
            let (seat, created, cursor) = if let Some(seat) = selected {
                (seat, false, None)
            } else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{CommandId, ProjectId, RunId, TaskId};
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
    fn start_observes_running_row_committed_while_immediate_transaction_waits_and_replays_receipt()
    {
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
        let mut writer = writer;
        let transaction = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let task = TaskId::new();
        let run = RunId::new();
        transaction
            .execute(
                "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,'Active work')",
                params![task.to_string(), project.to_string()],
            )
            .unwrap();
        transaction
            .execute(
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                 VALUES(?1,?2,?3,'{}','running',?4,1)",
                params![run.to_string(), project.to_string(), task.to_string(), seat.to_string()],
            )
            .unwrap();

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
        // writer's IMMEDIATE transaction. Commit the running row before allowing it to retry.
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
        assert_eq!(receipt.seat, candidate);
        assert!(receipt.created);
        assert_eq!(
            store.seat_view_snapshot(project, 100).unwrap().seats.len(),
            2
        );

        let changed = Connection::open(&database)
            .unwrap()
            .execute(
                "UPDATE runs SET state='completed' WHERE id=?1 AND project_id=?2",
                params![run.to_string(), project.to_string()],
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
            2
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
