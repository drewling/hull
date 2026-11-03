//! Explicit, bounded microphone capture for macOS.
//!
//! Creating a [`CaptureSession`] is the only operation that opens an input stream.
//! Call it only from a user-initiated recording action. Samples remain in a bounded
//! in-memory ring buffer and are discarded when the session is cancelled or dropped.

use std::{
    fmt,
    sync::mpsc::sync_channel,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use cpal::{
    FromSample, I24, Sample, SampleFormat, SizedSample, U24,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use hull_core::VoiceCancellation;
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Observer, Producer, Split},
};
use thiserror::Error;

const TRANSCRIBER_SAMPLE_RATE_HZ: u32 = 16_000;
const MAX_DEVICE_SAMPLE_RATE_HZ: u32 = 192_000;
const MAX_CHANNELS: u16 = 8;

/// Explicit resource limit selected by the capture caller before opening the microphone.
///
/// The capture buffer is sized for this duration. A caller can stop sooner with
/// [`CaptureSession::stop`] or discard the recording with [`CaptureSession::cancel`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureOptions {
    max_duration: Duration,
}

impl CaptureOptions {
    /// Sets the maximum audio duration that may be buffered for one recording.
    #[must_use]
    pub const fn with_max_duration(max_duration: Duration) -> Self {
        Self { max_duration }
    }

    /// Returns the selected maximum recording duration.
    #[must_use]
    pub const fn max_duration(self) -> Duration {
        self.max_duration
    }
}

/// A mono buffer resampled to the local transcriber's 16 kHz input rate.
pub struct CapturedAudio {
    samples: Vec<f32>,
    reached_duration_limit: bool,
}

impl CapturedAudio {
    /// Returns normalized mono samples. The slice is bounded by the selected capture duration.
    #[must_use]
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// Returns the sample rate expected by the local Parakeet transcriber.
    #[must_use]
    pub const fn sample_rate_hz(&self) -> u32 {
        TRANSCRIBER_SAMPLE_RATE_HZ
    }

    /// Returns whether capture stopped automatically at its selected duration limit.
    #[must_use]
    pub const fn reached_duration_limit(&self) -> bool {
        self.reached_duration_limit
    }
}

impl fmt::Debug for CapturedAudio {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CapturedAudio([REDACTED])")
    }
}

/// Failure to open, run, or finish a microphone capture session.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum CaptureError {
    #[error("microphone startup was cancelled")]
    Cancelled,
    #[error("no microphone input device is available")]
    NoInputDevice,
    #[error("microphone access is not authorized")]
    PermissionDenied,
    #[error("the microphone uses an unsupported audio format")]
    UnsupportedFormat,
    #[error("microphone capture exceeded its selected resource bound")]
    LimitExceeded,
    #[error("selected microphone duration must be positive and representable")]
    InvalidLimit,
    #[error("microphone audio buffer could not be allocated")]
    AllocationFailed,
    #[error("the microphone became unavailable")]
    DeviceUnavailable,
    #[error("microphone capture failed")]
    Failed,
}

/// One active microphone session. Dropping it stops the stream and discards audio.
pub struct CaptureSession {
    consumer: HeapCons<f32>,
    stop_requested: Arc<AtomicBool>,
    limit_reached: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<Result<(), CaptureError>>>,
    sample_rate_hz: u32,
    max_duration: Duration,
}

impl fmt::Debug for CaptureSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CaptureSession([ACTIVE])")
    }
}

impl CaptureSession {
    /// Opens and starts the default input device. Call only after an explicit user action.
    ///
    /// # Errors
    ///
    /// Returns a typed error when no input device exists, permission is denied, the device
    /// format is unsupported, the selected limit is invalid or too large, or the stream cannot
    /// be started.
    pub fn start(options: CaptureOptions) -> Result<Self, CaptureError> {
        Self::start_with_admission(options, || Ok(()))
    }

    /// Opens and starts the default input device only if this operation wins the cancellation
    /// token's startup-admission race immediately before the stream starts.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::Cancelled`] when cancellation wins startup admission, or another
    /// typed capture error when the device or stream cannot be started.
    pub fn start_cancellable(
        options: CaptureOptions,
        cancellation: VoiceCancellation,
    ) -> Result<Self, CaptureError> {
        Self::start_with_admission(options, move || {
            cancellation
                .try_admit_capture_start()
                .then_some(())
                .ok_or(CaptureError::Cancelled)
        })
    }

    fn start_with_admission(
        options: CaptureOptions,
        admission: impl FnOnce() -> Result<(), CaptureError> + Send + 'static,
    ) -> Result<Self, CaptureError> {
        if options.max_duration.is_zero() {
            return Err(CaptureError::InvalidLimit);
        }
        let device = cpal::default_host()
            .default_input_device()
            .ok_or(CaptureError::NoInputDevice)?;
        let supported = device
            .default_input_config()
            .map_err(|error| CaptureError::from_cpal(&error))?;
        let sample_rate_hz = supported.sample_rate();
        let channels = supported.channels();
        if sample_rate_hz == 0
            || sample_rate_hz > MAX_DEVICE_SAMPLE_RATE_HZ
            || channels == 0
            || channels > MAX_CHANNELS
        {
            return Err(CaptureError::UnsupportedFormat);
        }

        validate_capture_duration(
            sample_rate_hz,
            TRANSCRIBER_SAMPLE_RATE_HZ,
            options.max_duration,
        )?;
        let capacity = capture_capacity(sample_rate_hz, options.max_duration)?;
        let (producer, consumer) = capture_buffer(capacity)?;
        let limit_reached = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let error_flag = Arc::clone(&failed);
        let error_callback = move |_error: cpal::Error| {
            error_flag.store(true, Ordering::Release);
        };
        let stream = build_default_input_stream(
            &device,
            supported,
            channels,
            producer,
            Arc::clone(&limit_reached),
            error_callback,
        )?;
        Self::with_stream_admission(
            stream,
            consumer,
            sample_rate_hz,
            options.max_duration,
            limit_reached,
            failed,
            admission,
        )
    }

    fn with_stream_admission<S, A>(
        stream: S,
        consumer: HeapCons<f32>,
        sample_rate_hz: u32,
        max_duration: Duration,
        limit_reached: Arc<AtomicBool>,
        failed: Arc<AtomicBool>,
        admission: A,
    ) -> Result<Self, CaptureError>
    where
        S: CaptureStreamControl,
        A: FnOnce() -> Result<(), CaptureError> + Send + 'static,
    {
        validate_capture_duration(sample_rate_hz, TRANSCRIBER_SAMPLE_RATE_HZ, max_duration)?;
        let stop_requested = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_requested);
        let worker_limit = Arc::clone(&limit_reached);
        let worker_failed = Arc::clone(&failed);
        let (ready_sender, ready_receiver) = sync_channel(0);
        let supervisor = thread::Builder::new()
            .name("hull-microphone-capture".to_owned())
            .spawn(move || {
                let start_result = admission().and_then(|()| stream.start());
                if ready_sender.send(start_result).is_err() {
                    drop(stream);
                    return Err(CaptureError::Failed);
                }
                start_result?;

                while !worker_stop.load(Ordering::Acquire)
                    && !worker_limit.load(Ordering::Acquire)
                    && !worker_failed.load(Ordering::Acquire)
                {
                    thread::sleep(Duration::from_millis(5));
                }

                let pause_result = stream.pause();
                drop(stream);
                pause_result
            })
            .map_err(|_| CaptureError::Failed)?;

        match ready_receiver.recv() {
            Ok(Ok(())) => Ok(Self {
                consumer,
                stop_requested,
                limit_reached,
                failed,
                supervisor: Some(supervisor),
                sample_rate_hz,
                max_duration,
            }),
            Ok(Err(error)) => {
                let _ = supervisor.join();
                Err(error)
            }
            Err(_) => {
                let _ = supervisor.join();
                Err(CaptureError::Failed)
            }
        }
    }

    /// Returns whether the session is actively capturing audio.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        !self.stop_requested.load(Ordering::Acquire)
            && !self.limit_reached.load(Ordering::Acquire)
            && !self.failed.load(Ordering::Acquire)
            && self
                .supervisor
                .as_ref()
                .is_some_and(|supervisor| !supervisor.is_finished())
    }

    /// Stops capture, drains the bounded in-memory buffer, and resamples it to 16 kHz mono.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::DeviceUnavailable`] if the stream failed while recording, or
    /// [`CaptureError::LimitExceeded`] if resampling would exceed the selected duration, or
    /// [`CaptureError::AllocationFailed`] if a bounded audio allocation cannot be made. Reaching
    /// the caller-selected duration limit stops the stream and returns the captured audio with
    /// [`CapturedAudio::reached_duration_limit`] set.
    pub fn stop(mut self) -> Result<CapturedAudio, CaptureError> {
        self.stop_stream()?;
        if self.failed.load(Ordering::Acquire) {
            return Err(CaptureError::DeviceUnavailable);
        }

        let mut samples = Vec::new();
        samples
            .try_reserve_exact(self.consumer.occupied_len())
            .map_err(|_| CaptureError::AllocationFailed)?;
        while let Some(sample) = self.consumer.try_pop() {
            samples.push(sample);
        }
        if self.failed.load(Ordering::Acquire) {
            return Err(CaptureError::DeviceUnavailable);
        }
        Ok(CapturedAudio {
            samples: resample_linear(
                &samples,
                self.sample_rate_hz,
                TRANSCRIBER_SAMPLE_RATE_HZ,
                self.max_duration,
            )?,
            reached_duration_limit: self.limit_reached.load(Ordering::Acquire),
        })
    }

    /// Cancels capture and discards all buffered audio.
    pub fn cancel(self) {}

    fn stop_stream(&mut self) -> Result<(), CaptureError> {
        self.stop_requested.store(true, Ordering::Release);
        self.supervisor.take().map_or(Ok(()), |supervisor| {
            supervisor.join().map_err(|_| CaptureError::Failed)?
        })
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        let _ = self.stop_stream();
    }
}

trait CaptureStreamControl: Send + 'static {
    fn start(&self) -> Result<(), CaptureError>;
    fn pause(&self) -> Result<(), CaptureError>;
}

impl CaptureStreamControl for cpal::Stream {
    fn start(&self) -> Result<(), CaptureError> {
        StreamTrait::play(self).map_err(|error| CaptureError::from_cpal(&error))
    }

    fn pause(&self) -> Result<(), CaptureError> {
        StreamTrait::pause(self).map_err(|error| CaptureError::from_cpal(&error))
    }
}

fn build_input_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: u16,
    mut producer: HeapProd<f32>,
    limit_reached: Arc<AtomicBool>,
    error_callback: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, CaptureError>
where
    T: Sample + SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    device
        .build_input_stream::<T, _, _>(
            config,
            move |input, _| {
                push_mono_frames(input, channels, &mut producer, &limit_reached);
            },
            error_callback,
            Some(Duration::from_secs(1)),
        )
        .map_err(|error| CaptureError::from_cpal(&error))
}

fn build_default_input_stream(
    device: &cpal::Device,
    supported: cpal::SupportedStreamConfig,
    channels: u16,
    producer: HeapProd<f32>,
    limit_reached: Arc<AtomicBool>,
    error_callback: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, CaptureError> {
    macro_rules! build {
        ($sample:ty) => {
            build_input_stream::<$sample>(
                device,
                supported.config(),
                channels,
                producer,
                limit_reached,
                error_callback,
            )
        };
    }

    match supported.sample_format() {
        SampleFormat::I8 => build!(i8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I24 => build!(I24),
        SampleFormat::I32 => build!(i32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U8 => build!(u8),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U24 => build!(U24),
        SampleFormat::U32 => build!(u32),
        SampleFormat::U64 => build!(u64),
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        format => Err(CaptureError::unsupported_sample_format(format)),
    }
}

fn push_mono_frames<T>(
    input: &[T],
    channel_count: u16,
    producer: &mut HeapProd<f32>,
    limit_reached: &AtomicBool,
) where
    T: Sample,
    f32: FromSample<T>,
{
    for frame in input.chunks_exact(usize::from(channel_count)) {
        let mono = frame
            .iter()
            .map(|sample| f32::from_sample(*sample))
            .sum::<f32>()
            / f32::from(channel_count);
        if producer.try_push(mono).is_err() {
            limit_reached.store(true, Ordering::Release);
            break;
        }
        if producer.vacant_len() == 0 {
            limit_reached.store(true, Ordering::Release);
            break;
        }
    }
}

fn capture_capacity(sample_rate_hz: u32, max_duration: Duration) -> Result<usize, CaptureError> {
    if sample_rate_hz == 0 {
        return Err(CaptureError::UnsupportedFormat);
    }
    if max_duration.is_zero() {
        return Err(CaptureError::InvalidLimit);
    }
    let scaled_samples = max_duration
        .as_nanos()
        .checked_mul(u128::from(sample_rate_hz))
        .ok_or(CaptureError::InvalidLimit)?;
    let capacity = scaled_samples
        .checked_div(1_000_000_000)
        .and_then(|samples| usize::try_from(samples).ok())
        .ok_or(CaptureError::InvalidLimit)?;
    if capacity == 0 {
        return Err(CaptureError::InvalidLimit);
    }
    Ok(capacity)
}

fn validate_capture_duration(
    source_rate_hz: u32,
    target_rate_hz: u32,
    max_duration: Duration,
) -> Result<(), CaptureError> {
    capture_capacity(source_rate_hz, max_duration)?;
    capture_capacity(target_rate_hz, max_duration)?;
    Ok(())
}

fn capture_buffer(capacity: usize) -> Result<(HeapProd<f32>, HeapCons<f32>), CaptureError> {
    Ok(HeapRb::<f32>::try_new(capacity)
        .map_err(|_| CaptureError::AllocationFailed)?
        .split())
}

fn resample_linear(
    samples: &[f32],
    source_rate_hz: u32,
    target_rate_hz: u32,
    max_duration: Duration,
) -> Result<Vec<f32>, CaptureError> {
    if source_rate_hz == 0 || target_rate_hz == 0 {
        return Err(CaptureError::UnsupportedFormat);
    }
    let max_output_len = capture_capacity(target_rate_hz, max_duration)?;
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    if source_rate_hz == target_rate_hz {
        if samples.len() > max_output_len {
            return Err(CaptureError::LimitExceeded);
        }
        let mut output = Vec::new();
        output
            .try_reserve_exact(samples.len())
            .map_err(|_| CaptureError::AllocationFailed)?;
        output.extend_from_slice(samples);
        return Ok(output);
    }

    let output_len = (samples.len() as u128)
        .checked_mul(u128::from(target_rate_hz))
        .and_then(|count| count.checked_div(u128::from(source_rate_hz)))
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(CaptureError::LimitExceeded)?;
    if output_len > max_output_len {
        return Err(CaptureError::LimitExceeded);
    }

    let mut output = Vec::new();
    output
        .try_reserve_exact(output_len)
        .map_err(|_| CaptureError::AllocationFailed)?;
    for output_index in 0..output_len {
        let source_position = u128::try_from(output_index)
            .map_err(|_| CaptureError::LimitExceeded)?
            .checked_mul(u128::from(source_rate_hz))
            .ok_or(CaptureError::LimitExceeded)?;
        let denominator = u128::from(target_rate_hz);
        let left_index = usize::try_from(source_position / denominator)
            .map_err(|_| CaptureError::LimitExceeded)?
            .min(samples.len() - 1);
        let right_index = (left_index + 1).min(samples.len() - 1);
        let remainder = u32::try_from(source_position % denominator)
            .map_err(|_| CaptureError::LimitExceeded)?;
        let fraction = f64::from(remainder) / f64::from(target_rate_hz);
        let left = samples[left_index];
        let right = samples[right_index];
        #[allow(clippy::cast_possible_truncation)]
        let value = f64::from(left) + f64::from(right - left) * fraction;
        #[allow(clippy::cast_possible_truncation)]
        let value = value as f32;
        output.push(value);
    }
    Ok(output)
}

impl CaptureError {
    fn from_cpal(error: &cpal::Error) -> Self {
        match error.kind() {
            cpal::ErrorKind::PermissionDenied => Self::PermissionDenied,
            cpal::ErrorKind::DeviceNotAvailable => Self::DeviceUnavailable,
            cpal::ErrorKind::UnsupportedConfig | cpal::ErrorKind::UnsupportedOperation => {
                Self::UnsupportedFormat
            }
            _ => Self::Failed,
        }
    }

    fn unsupported_sample_format(_format: SampleFormat) -> Self {
        Self::UnsupportedFormat
    }
}

#[cfg(test)]
mod tests {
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
        CaptureError, CaptureOptions, CaptureSession, CaptureStreamControl, capture_buffer,
        capture_capacity, push_mono_frames, resample_linear, validate_capture_duration,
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
    fn capture_buffer_reports_unallocatable_selected_resources() {
        assert_eq!(
            capture_buffer(usize::MAX).err(),
            Some(CaptureError::AllocationFailed)
        );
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
}
