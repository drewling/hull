use super::*;

#[test]
fn mcp_cycle_follows_a_completed_cohort_in_the_requested_order() {
    let mut state = RunState {
        prepared_seat_count: MAX_COHORT_SEATS,
        prepared: true,
        ..RunState::default()
    };

    assert!(next_mcp_cycle_stage(&state, 1).is_err());
    state.start_requested = true;
    assert!(next_mcp_cycle_stage(&state, 1).is_err());
    state.completed = MAX_COHORT_SEATS;

    let mut stages = Vec::new();
    for count in MCP_CYCLE_STAGES {
        let (index, expected) = next_mcp_cycle_stage(&state, count).unwrap();
        stages.push(expected);
        state.mcp_cycle_stage = index + 1;
        state.mcp_cycle_stage_counts.push(count);
        state.completed += count;
    }

    assert_eq!(stages, [1, 20, 1]);
    assert!(next_mcp_cycle_stage(&state, 1).is_err());
}

#[test]
fn dropping_control_cancels_and_joins_an_outstanding_idle_wait() {
    let state = Arc::new(Mutex::new(RunState {
        active: 1,
        ..RunState::default()
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let worker_state = Arc::clone(&state);
    let (started, started_rx) = std::sync::mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let worker = thread::spawn(move || {
        let _ = started.send(());
        worker_cancelled.store(
            wait_idle(&worker_state, &worker_stop, Duration::from_secs(2)).is_err(),
            Ordering::Release,
        );
    });
    started_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("idle wait worker started");

    let control = FootprintProofControl {
        stop,
        worker: Some(worker),
        socket: PathBuf::new(),
    };
    let started_at = Instant::now();
    drop(control);

    assert!(started_at.elapsed() < Duration::from_secs(1));
    assert!(cancelled.load(Ordering::Acquire));
}
