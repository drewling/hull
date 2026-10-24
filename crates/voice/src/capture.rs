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
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Observer, Producer, Split},
};
use thiserror::Error;

const TRANSCRIBER_SAMPLE_RATE_HZ: u32 = 16_000;
const MAX_CAPTURE_SECONDS: u32 = 30;
const MAX_DEVICE_SAMPLE_RATE_HZ: u32 = 192_000;
const MAX_CHANNELS: u16 = 8;

/// A mono buffer resampled to the local transcriber's 16 kHz input rate.
pub struct CapturedAudio {
    samples: Vec<f32>,
    reached_time_limit: bool,
}

impl CapturedAudio {
    /// Returns normalized mono samples. The slice is bounded to 30 seconds.
    #[must_use]
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// Returns the sample rate expected by the local Parakeet transcriber.
    #[must_use]
    pub const fn sample_rate_hz(&self) -> u32 {
        TRANSCRIBER_SAMPLE_RATE_HZ
    }

    /// Returns whether capture stopped automatically at its 30-second audio limit.
    #[must_use]
    pub const fn reached_time_limit(&self) -> bool {
        self.reached_time_limit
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
    #[error("no microphone input device is available")]
    NoInputDevice,
    #[error("microphone access is not authorized")]
    PermissionDenied,
    #[error("the microphone uses an unsupported audio format")]
    UnsupportedFormat,
    #[error("microphone capture exceeded its 30 second limit")]
    LimitExceeded,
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
    supervisor_finished: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<Result<(), CaptureError>>>,
    sample_rate_hz: u32,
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
    /// format is unsupported, or the stream cannot be started.
    pub fn start() -> Result<Self, CaptureError> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or(CaptureError::NoInputDevice)?;
        let supported = device
            .default_input_config()
            .map_err(CaptureError::from_cpal)?;
        let sample_rate_hz = supported.sample_rate();
        let channels = supported.channels();
        if sample_rate_hz == 0
            || sample_rate_hz > MAX_DEVICE_SAMPLE_RATE_HZ
            || channels == 0
            || channels > MAX_CHANNELS
        {
            return Err(CaptureError::UnsupportedFormat);
        }

        let capacity = capture_capacity(sample_rate_hz)?;
        let (producer, consumer) = HeapRb::<f32>::new(capacity).split();
        let limit_reached = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let stream_config = supported.config();
        let error_flag = Arc::clone(&failed);
        let error_callback = move |_error: cpal::Error| {
            error_flag.store(true, Ordering::Release);
        };

        let stream = match supported.sample_format() {
            SampleFormat::I8 => build_input_stream::<i8>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::I16 => build_input_stream::<i16>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::I24 => build_input_stream::<I24>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::I32 => build_input_stream::<i32>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::I64 => build_input_stream::<i64>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::U8 => build_input_stream::<u8>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::U16 => build_input_stream::<u16>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::U24 => build_input_stream::<U24>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::U32 => build_input_stream::<u32>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::U64 => build_input_stream::<u64>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::F32 => build_input_stream::<f32>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            SampleFormat::F64 => build_input_stream::<f64>(
                &device,
                stream_config,
                channels,
                producer,
                Arc::clone(&limit_reached),
                error_callback,
            ),
            format => return Err(CaptureError::unsupported_sample_format(format)),
        }?;
        Self::with_stream(stream, consumer, sample_rate_hz, limit_reached, failed)
    }

    fn with_stream<S: CaptureStreamControl>(
        stream: S,
        consumer: HeapCons<f32>,
        sample_rate_hz: u32,
        limit_reached: Arc<AtomicBool>,
        failed: Arc<AtomicBool>,
    ) -> Result<Self, CaptureError> {
        let stop_requested = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_requested);
        let worker_limit = Arc::clone(&limit_reached);
        let worker_failed = Arc::clone(&failed);
        let supervisor_finished = Arc::new(AtomicBool::new(false));
        let worker_finished = Arc::clone(&supervisor_finished);
        let (ready_sender, ready_receiver) = sync_channel(0);
        let supervisor = thread::Builder::new()
            .name("hull-microphone-capture".to_owned())
            .spawn(move || {
                let _finished = SetAtomicOnDrop(worker_finished);
                let start_result = stream.start();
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
                supervisor_finished,
                supervisor: Some(supervisor),
                sample_rate_hz,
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
            && !self.supervisor_finished.load(Ordering::Acquire)
    }

    /// Stops capture, drains the bounded in-memory buffer, and resamples it to 16 kHz mono.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::DeviceUnavailable`] if the stream failed while recording, or
    /// [`CaptureError::LimitExceeded`] if resampling would exceed the output bound. Reaching
    /// the 30-second capture limit stops the stream and returns the audio captured so far.
    pub fn stop(mut self) -> Result<CapturedAudio, CaptureError> {
        self.stop_stream()?;
        if self.failed.load(Ordering::Acquire) {
            return Err(CaptureError::DeviceUnavailable);
        }

        let mut samples = Vec::with_capacity(self.consumer.occupied_len());
        while let Some(sample) = self.consumer.try_pop() {
            samples.push(sample);
        }
        if self.failed.load(Ordering::Acquire) {
            return Err(CaptureError::DeviceUnavailable);
        }
        Ok(CapturedAudio {
            samples: resample_linear(&samples, self.sample_rate_hz, TRANSCRIBER_SAMPLE_RATE_HZ)?,
            reached_time_limit: self.limit_reached.load(Ordering::Acquire),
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

struct SetAtomicOnDrop(Arc<AtomicBool>);

impl Drop for SetAtomicOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl CaptureStreamControl for cpal::Stream {
    fn start(&self) -> Result<(), CaptureError> {
        StreamTrait::play(self).map_err(CaptureError::from_cpal)
    }

    fn pause(&self) -> Result<(), CaptureError> {
        StreamTrait::pause(self).map_err(CaptureError::from_cpal)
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
    let channel_count = usize::from(channels);
    device
        .build_input_stream::<T, _, _>(
            config,
            move |input, _| {
                push_mono_frames(input, channel_count, &mut producer, &limit_reached);
            },
            error_callback,
            Some(Duration::from_secs(1)),
        )
        .map_err(CaptureError::from_cpal)
}

fn push_mono_frames<T>(
    input: &[T],
    channel_count: usize,
    producer: &mut HeapProd<f32>,
    limit_reached: &AtomicBool,
) where
    T: Sample,
    f32: FromSample<T>,
{
    for frame in input.chunks_exact(channel_count) {
        let mono = frame
            .iter()
            .map(|sample| f32::from_sample(*sample))
            .sum::<f32>()
            / channel_count as f32;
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

fn capture_capacity(sample_rate_hz: u32) -> Result<usize, CaptureError> {
    let capacity = sample_rate_hz
        .checked_mul(MAX_CAPTURE_SECONDS)
        .and_then(|samples| usize::try_from(samples).ok())
        .ok_or(CaptureError::UnsupportedFormat)?;
    if capacity == 0 {
        return Err(CaptureError::UnsupportedFormat);
    }
    Ok(capacity)
}

fn resample_linear(
    samples: &[f32],
    source_rate_hz: u32,
    target_rate_hz: u32,
) -> Result<Vec<f32>, CaptureError> {
    if source_rate_hz == 0 || target_rate_hz == 0 {
        return Err(CaptureError::UnsupportedFormat);
    }
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    if source_rate_hz == target_rate_hz {
        return Ok(samples.to_vec());
    }

    let output_len = (samples.len() as u128)
        .checked_mul(u128::from(target_rate_hz))
        .and_then(|count| count.checked_div(u128::from(source_rate_hz)))
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(CaptureError::LimitExceeded)?;
    let max_output_len = usize::try_from(target_rate_hz)
        .ok()
        .and_then(|rate| rate.checked_mul(MAX_CAPTURE_SECONDS as usize))
        .ok_or(CaptureError::LimitExceeded)?;
    if output_len > max_output_len {
        return Err(CaptureError::LimitExceeded);
    }

    let mut output = Vec::with_capacity(output_len);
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
    fn from_cpal(error: cpal::Error) -> Self {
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
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    use ringbuf::{HeapRb, traits::Split};

    use super::{
        CaptureError, CaptureSession, CaptureStreamControl, MAX_CAPTURE_SECONDS, capture_capacity,
        push_mono_frames, resample_linear,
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
        let (producer, consumer) = HeapRb::<f32>::new(capacity).split();
        let limit_reached = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let state = Arc::new(FakeStreamState::default());
        let session = CaptureSession::with_stream(
            FakeStream {
                state: Arc::clone(&state),
                start_error: None,
            },
            consumer,
            16_000,
            Arc::clone(&limit_reached),
            Arc::clone(&failed),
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
        let output = resample_linear(&[0.0, 1.0, 0.0, 1.0], 2, 4)
            .expect("valid sample rates should resample");
        assert_eq!(output, [0.0, 0.5, 1.0, 0.5, 0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn capture_buffer_is_bounded_to_thirty_seconds() {
        assert_eq!(
            capture_capacity(48_000).unwrap(),
            48_000 * MAX_CAPTURE_SECONDS as usize
        );
        assert_eq!(capture_capacity(0), Err(CaptureError::UnsupportedFormat));
    }

    #[test]
    fn fake_pcm_reaching_the_capture_cap_stops_and_returns_bounded_audio() {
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

        let audio = session.stop().expect("capped capture should be retained");
        assert_eq!(audio.samples(), [0.1, 0.2, 0.3, 0.4]);
        assert!(audio.reached_time_limit());
    }

    #[test]
    fn dropping_capture_session_stops_and_drops_the_stream() {
        let (session, _, _, _, state) = fake_session(4);
        assert!(state.started.load(Ordering::Acquire));

        drop(session);

        assert!(state.paused.load(Ordering::Acquire));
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
        let error = CaptureSession::with_stream(
            FakeStream {
                state: Arc::clone(&state),
                start_error: Some(CaptureError::PermissionDenied),
            },
            consumer,
            16_000,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        )
        .expect_err("failed stream startup must not return a session");

        assert_eq!(error, CaptureError::PermissionDenied);
        assert!(state.dropped.load(Ordering::Acquire));
    }

    #[test]
    fn resampling_rejects_zero_sample_rates_and_preserves_empty_audio() {
        assert_eq!(
            resample_linear(&[0.1], 0, 16_000),
            Err(CaptureError::UnsupportedFormat)
        );
        assert!(resample_linear(&[], 48_000, 16_000).unwrap().is_empty());
    }
}
