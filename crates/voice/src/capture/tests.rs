use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use hull_core::VoiceCancellation;
use ringbuf::{HeapRb, traits::Split};

use super::{
    CaptureError, CaptureOptions, CaptureSession, CaptureStreamControl, capture_capacity,
    push_mono_frames, resample_linear, validate_capture_duration,
};

#[derive(Default)]
struct FakeStreamState {
    started: AtomicBool,
    paused: AtomicBool,
    dropped: AtomicBool,
}

struct FakeStream {
    state: Arc<FakeStreamState>,
    start_error: Option<CaptureError>,
}

impl CaptureStreamControl for FakeStream {
    fn start(&self) -> Result<(), CaptureError> {
        if let Some(error) = self.start_error {
            return Err(error);
        }
        self.state.started.store(true, Ordering::Release);
        Ok(())
    }

    fn pause(&self) -> Result<(), CaptureError> {
        self.state.paused.store(true, Ordering::Release);
        Ok(())
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.state.dropped.store(true, Ordering::Release);
    }
}

fn fake_session(
    capacity: usize,
) -> (
    CaptureSession,
    ringbuf::HeapProd<f32>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<FakeStreamState>,
) {
    fake_session_with_limit(capacity, Duration::from_secs(1))
}

fn fake_session_with_limit(
    capacity: usize,
    max_duration: Duration,
) -> (
    CaptureSession,
    ringbuf::HeapProd<f32>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<FakeStreamState>,
) {
    let (producer, consumer) = HeapRb::<f32>::new(capacity).split();
    let limit_reached = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let state = Arc::new(FakeStreamState::default());
    let session = CaptureSession::with_stream_admission(
        FakeStream {
            state: Arc::clone(&state),
            start_error: None,
        },
        consumer,
        16_000,
        max_duration,
        Arc::clone(&limit_reached),
        Arc::clone(&failed),
        || Ok(()),
    )
    .expect("fake stream should start");
    (session, producer, limit_reached, failed, state)
}

fn wait_for_stream_drop(state: &FakeStreamState) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while !state.dropped.load(Ordering::Acquire) && Instant::now() < deadline {
        thread::yield_now();
    }
    assert!(
        state.dropped.load(Ordering::Acquire),
        "stream was not dropped"
    );
}

#[test]
fn resampling_converts_device_rate_to_transcriber_rate() {
    let output = resample_linear(&[0.0, 1.0, 0.0, 1.0], 2, 4, Duration::from_secs(2))
        .expect("valid sample rates should resample");
    assert_eq!(output, [0.0, 0.5, 1.0, 0.5, 0.0, 0.5, 1.0, 1.0]);
}

#[test]
fn capture_buffer_uses_the_explicit_selected_duration() {
    assert_eq!(
        capture_capacity(48_000, Duration::from_secs(45)).unwrap(),
        48_000 * 45
    );
    assert_eq!(
        capture_capacity(0, Duration::from_secs(45)),
        Err(CaptureError::UnsupportedFormat)
    );
    assert_eq!(
        capture_capacity(48_000, Duration::ZERO),
        Err(CaptureError::InvalidLimit)
    );
    assert_eq!(
        capture_capacity(48_000, Duration::MAX),
        Err(CaptureError::InvalidLimit)
    );
    assert_eq!(
        CaptureSession::start(CaptureOptions::with_max_duration(Duration::ZERO)).err(),
        Some(CaptureError::InvalidLimit)
    );
}

#[test]
fn user_stop_below_selected_limit_returns_audio_without_limit_outcome() {
    let max_duration = Duration::from_secs(1);
    let capacity = capture_capacity(16_000, max_duration).unwrap();
    let (session, mut producer, limit_reached, _, _) =
        fake_session_with_limit(capacity, max_duration);

    push_mono_frames(&[0.1, 0.2], 1, &mut producer, &limit_reached);
    assert!(session.is_recording());
    assert!(!limit_reached.load(Ordering::Acquire));

    let audio = session
        .stop()
        .expect("user stop should preserve captured audio");
    assert_eq!(audio.samples().len(), 2);
    assert!(!audio.reached_duration_limit());
}

#[test]
fn capture_rejects_duration_unrepresentable_at_transcriber_rate_before_start() {
    let max_duration = Duration::from_micros(30);
    assert_eq!(capture_capacity(48_000, max_duration), Ok(1));
    assert_eq!(
        validate_capture_duration(48_000, 16_000, max_duration),
        Err(CaptureError::InvalidLimit)
    );

    let (_producer, consumer) = HeapRb::<f32>::new(1).split();
    let state = Arc::new(FakeStreamState::default());
    let error = CaptureSession::with_stream_admission(
        FakeStream {
            state: Arc::clone(&state),
            start_error: None,
        },
        consumer,
        48_000,
        max_duration,
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        || Ok(()),
    )
    .expect_err("duration must hold at both the device and transcriber rates");

    assert_eq!(error, CaptureError::InvalidLimit);
    assert!(!state.started.load(Ordering::Acquire));
    assert!(state.dropped.load(Ordering::Acquire));
}

#[test]
fn capture_continues_past_thirty_seconds_until_selected_limit() {
    let max_duration = Duration::from_secs(31);
    let capacity = capture_capacity(16_000, max_duration).unwrap();
    let (session, mut producer, limit_reached, _, state) =
        fake_session_with_limit(capacity, max_duration);

    let before_limit = vec![0.1_f32; capacity - 1];
    push_mono_frames(&before_limit, 1, &mut producer, &limit_reached);
    assert!(session.is_recording());
    assert!(!limit_reached.load(Ordering::Acquire));

    push_mono_frames(&[0.2_f32, 0.3], 1, &mut producer, &limit_reached);
    assert!(!session.is_recording());
    wait_for_stream_drop(&state);
    assert!(state.paused.load(Ordering::Acquire));

    let audio = session.stop().expect("selected duration cap retains audio");
    assert_eq!(audio.samples().len(), capacity);
    assert!(audio.reached_duration_limit());
}

#[test]
fn buffer_capacity_exhaustion_stops_and_reports_bounded_audio() {
    let (session, mut producer, limit_reached, _, state) = fake_session(4);
    push_mono_frames(
        &[0.1_f32, 0.2, 0.3, 0.4, 0.5],
        1,
        &mut producer,
        &limit_reached,
    );

    assert!(limit_reached.load(Ordering::Acquire));
    assert!(!session.is_recording());
    wait_for_stream_drop(&state);
    assert!(state.paused.load(Ordering::Acquire));

    let audio = session.stop().expect("selected limit should retain audio");
    assert_eq!(audio.samples(), [0.1, 0.2, 0.3, 0.4]);
    assert!(audio.reached_duration_limit());
}

#[test]
fn cancelling_capture_session_stops_and_discards_the_stream() {
    let (session, _, _, _, state) = fake_session(4);
    assert!(state.started.load(Ordering::Acquire));

    session.cancel();

    assert!(state.paused.load(Ordering::Acquire));
    assert!(state.dropped.load(Ordering::Acquire));
}

#[test]
fn cancellation_winning_at_stream_start_admission_never_starts_input() {
    let cancellation = VoiceCancellation::new();
    let admission_barrier = Arc::new(Barrier::new(2));
    let continue_barrier = Arc::new(Barrier::new(2));
    let state = Arc::new(FakeStreamState::default());
    let worker_state = Arc::clone(&state);
    let worker_cancellation = cancellation.clone();
    let worker_barrier = Arc::clone(&admission_barrier);
    let worker_continue_barrier = Arc::clone(&continue_barrier);
    let startup = thread::spawn(move || {
        let (_producer, consumer) = HeapRb::<f32>::new(4).split();
        CaptureSession::with_stream_admission(
            FakeStream {
                state: worker_state,
                start_error: None,
            },
            consumer,
            16_000,
            Duration::from_secs(1),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            move || {
                worker_barrier.wait();
                worker_continue_barrier.wait();
                worker_cancellation
                    .try_admit_capture_start()
                    .then_some(())
                    .ok_or(CaptureError::Cancelled)
            },
        )
    });

    admission_barrier.wait();
    cancellation.cancel();
    continue_barrier.wait();
    let result = startup.join().expect("startup thread should finish");

    assert_eq!(result.err(), Some(CaptureError::Cancelled));
    assert!(!state.started.load(Ordering::Acquire));
    assert!(state.dropped.load(Ordering::Acquire));
}

#[test]
fn cancellation_after_start_admission_drops_the_started_stream() {
    let cancellation = VoiceCancellation::new();
    let admitted_barrier = Arc::new(Barrier::new(2));
    let continue_barrier = Arc::new(Barrier::new(2));
    let state = Arc::new(FakeStreamState::default());
    let worker_state = Arc::clone(&state);
    let worker_cancellation = cancellation.clone();
    let worker_admitted_barrier = Arc::clone(&admitted_barrier);
    let worker_continue_barrier = Arc::clone(&continue_barrier);
    let startup = thread::spawn(move || {
        let (_producer, consumer) = HeapRb::<f32>::new(4).split();
        CaptureSession::with_stream_admission(
            FakeStream {
                state: worker_state,
                start_error: None,
            },
            consumer,
            16_000,
            Duration::from_secs(1),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            move || {
                let admitted = worker_cancellation.try_admit_capture_start();
                worker_admitted_barrier.wait();
                worker_continue_barrier.wait();
                admitted.then_some(()).ok_or(CaptureError::Cancelled)
            },
        )
    });

    admitted_barrier.wait();
    cancellation.cancel();
    continue_barrier.wait();
    let session = startup
        .join()
        .expect("startup thread should finish")
        .expect("startup admission won before cancellation");

    assert!(cancellation.is_cancelled());
    assert!(state.started.load(Ordering::Acquire));
    session.cancel();
    assert!(state.dropped.load(Ordering::Acquire));
}

#[test]
fn stream_error_stops_and_drops_the_stream() {
    let (session, _, _, failed, state) = fake_session(4);
    failed.store(true, Ordering::Release);
    wait_for_stream_drop(&state);
    assert!(state.paused.load(Ordering::Acquire));

    let error = session
        .stop()
        .expect_err("failed stream must not return audio");
    assert_eq!(error, CaptureError::DeviceUnavailable);
}

#[test]
fn stream_start_error_drops_the_stream_without_returning_a_session() {
    let (_producer, consumer) = HeapRb::<f32>::new(4).split();
    let state = Arc::new(FakeStreamState::default());
    let error = CaptureSession::with_stream_admission(
        FakeStream {
            state: Arc::clone(&state),
            start_error: Some(CaptureError::PermissionDenied),
        },
        consumer,
        16_000,
        Duration::from_secs(1),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        || Ok(()),
    )
    .expect_err("failed stream startup must not return a session");

    assert_eq!(error, CaptureError::PermissionDenied);
    assert!(state.dropped.load(Ordering::Acquire));
}

#[test]
fn resampling_rejects_zero_sample_rates_and_preserves_empty_audio() {
    assert_eq!(
        resample_linear(&[0.1], 0, 16_000, Duration::from_secs(1)),
        Err(CaptureError::UnsupportedFormat)
    );
    assert_eq!(
        resample_linear(&[], 48_000, 16_000, Duration::from_secs(1)).unwrap(),
        Vec::<f32>::new()
    );
}

#[test]
fn resampling_rejects_audio_beyond_the_selected_duration() {
    assert_eq!(
        resample_linear(&[0.1, 0.2], 16_000, 16_000, Duration::from_micros(100)),
        Err(CaptureError::LimitExceeded)
    );
}
