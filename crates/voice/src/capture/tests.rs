use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ringbuf::{HeapRb, traits::Split};

use super::{
    CaptureError, CaptureSession, CaptureStreamControl, push_mono_frames, resample_linear,
};

#[derive(Default)]
struct FakeStreamState {
    started: AtomicBool,
    paused: AtomicBool,
    dropped: AtomicBool,
}

struct FakeStream(Arc<FakeStreamState>);

impl CaptureStreamControl for FakeStream {
    fn start(&self) -> Result<(), CaptureError> {
        self.0.started.store(true, Ordering::Release);
        Ok(())
    }

    fn pause(&self) -> Result<(), CaptureError> {
        self.0.paused.store(true, Ordering::Release);
        Ok(())
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.0.dropped.store(true, Ordering::Release);
    }
}

fn fake_session(
    capacity: usize,
) -> (
    CaptureSession,
    ringbuf::HeapProd<f32>,
    Arc<AtomicBool>,
    Arc<FakeStreamState>,
) {
    let max_duration = Duration::from_secs(1);
    let (producer, consumer) = HeapRb::<f32>::new(capacity).split();
    let limit_reached = Arc::new(AtomicBool::new(false));
    let state = Arc::new(FakeStreamState::default());
    let session = CaptureSession::with_stream_admission(
        FakeStream(Arc::clone(&state)),
        consumer,
        16_000,
        max_duration,
        Arc::clone(&limit_reached),
        Arc::new(AtomicBool::new(false)),
        || Ok(()),
    )
    .expect("fake stream should start");
    (session, producer, limit_reached, state)
}

#[test]
fn resampling_converts_device_rate_to_transcriber_rate() {
    let output = resample_linear(&[0.0, 1.0, 0.0, 1.0], 2, 4, Duration::from_secs(2))
        .expect("valid sample rates should resample");
    assert_eq!(output, [0.0, 0.5, 1.0, 0.5, 0.0, 0.5, 1.0, 1.0]);
}

#[test]
fn user_stop_below_selected_limit_returns_captured_audio() {
    let (session, mut producer, limit_reached, state) = fake_session(4);
    assert!(state.started.load(Ordering::Acquire));

    push_mono_frames(&[0.1, 0.2], 1, &mut producer, &limit_reached);
    assert!(session.is_recording());

    let audio = session
        .stop()
        .expect("user stop should preserve captured audio");
    assert_eq!(audio.samples(), [0.1, 0.2]);
    assert!(!audio.reached_duration_limit());
    assert!(!limit_reached.load(Ordering::Acquire));
    assert!(state.paused.load(Ordering::Acquire));
    assert!(state.dropped.load(Ordering::Acquire));

    let (session, mut producer, limit_reached, state) = fake_session(2);
    push_mono_frames(&[0.1, 0.2, 0.3], 1, &mut producer, &limit_reached);
    assert!(!session.is_recording());
    let audio = session
        .stop()
        .expect("buffer limit should retain captured audio");
    assert_eq!(audio.samples(), [0.1, 0.2]);
    assert!(audio.reached_duration_limit());
    assert!(state.paused.load(Ordering::Acquire));
    assert!(state.dropped.load(Ordering::Acquire));
}
