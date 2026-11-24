use std::{
    error::Error,
    fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[expect(
    clippy::disallowed_methods,
    reason = "The standalone benchmark polls the app log for its real first-frame event."
)]
pub(super) fn wait_for_first_usable_frame(
    stderr_path: &Path,
    pid: i32,
    timeout: Duration,
) -> Result<(f64, bool), Box<dyn Error>> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        match fs::read_to_string(stderr_path) {
            Ok(log) => {
                if let Some(frame) = parse_first_usable_frame(&log)? {
                    return Ok(frame);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if !super::process_is_running(pid)? {
            return Err("desktop host exited before its first usable shell frame".into());
        }
        thread::sleep(Duration::from_millis(250));
    }
    Err("desktop host did not render a first usable shell frame before timeout".into())
}

fn parse_first_usable_frame(log: &str) -> Result<Option<(f64, bool)>, Box<dyn Error>> {
    let Some(line) = log
        .lines()
        .find(|line| line.contains("first usable shell frame"))
    else {
        return Ok(None);
    };
    let Some((_, event_fields)) = line.split_once("first usable shell frame") else {
        return Ok(None);
    };
    let elapsed_ms = trace_field(event_fields, "first_usable_frame_ms=")
        .ok_or("first usable shell frame trace is missing its elapsed time")?
        .parse::<f64>()?;
    let runtime_result = trace_field(event_fields, "runtime_result=")
        .ok_or("first usable shell frame trace is missing its runtime result")?
        .trim_matches('"');
    match runtime_result {
        "ready" => Ok(Some((elapsed_ms, false))),
        "retryable_error" => Ok(Some((elapsed_ms, true))),
        _ => Err("first usable shell frame trace has an unexpected runtime result".into()),
    }
}

fn trace_field<'a>(line: &'a str, field: &str) -> Option<&'a str> {
    line.split_whitespace()
        .find_map(|part| part.strip_prefix(field))
}

#[expect(
    clippy::disallowed_methods,
    reason = "The RSS benchmark needs one-second wall-clock sample intervals."
)]
pub(super) fn sample_process_rss(pid: i32) -> Result<(u64, u64, u64), Box<dyn Error>> {
    let mut samples = Vec::with_capacity(super::RSS_SAMPLE_COUNT);
    samples.push(process_rss(pid)?);
    for _ in 1..super::RSS_SAMPLE_COUNT {
        thread::sleep(super::RSS_SAMPLE_INTERVAL);
        samples.push(process_rss(pid)?);
    }
    let minimum = samples
        .iter()
        .copied()
        .min()
        .ok_or("RSS sample window was empty")?;
    let maximum = samples
        .iter()
        .copied()
        .max()
        .ok_or("RSS sample window was empty")?;
    Ok((minimum, super::median_u64(samples)?, maximum))
}

fn process_rss(pid: i32) -> Result<u64, Box<dyn Error>> {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()?;
    Ok(String::from_utf8(output.stdout)?.trim().parse()?)
}

pub(super) fn process_cpu_seconds(pid: i32) -> Result<f64, Box<dyn Error>> {
    let output = Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()?;
    if !output.status.success() {
        return Err(format!("could not read CPU time for process {pid}").into());
    }
    let text = String::from_utf8(output.stdout)?;
    let fields = text.trim().split(':').collect::<Vec<_>>();
    let (hours, minutes, seconds) = match fields.as_slice() {
        [minutes, seconds] => (0.0, minutes.parse::<f64>()?, seconds.parse::<f64>()?),
        [hours, minutes, seconds] => (
            hours.parse::<f64>()?,
            minutes.parse::<f64>()?,
            seconds.parse::<f64>()?,
        ),
        _ => return Err("unexpected process CPU time format".into()),
    };
    Ok(hours * 3_600.0 + minutes * 60.0 + seconds)
}

#[cfg(test)]
mod tests {
    use super::parse_first_usable_frame;

    #[test]
    fn footprint_frame_parser_extracts_elapsed_time_and_runtime_result() {
        let ready = r#"2026-11-24T10:36:24.279204Z  INFO cold_launch_to_first_usable_frame{first_usable_frame_ms=243.5 runtime_result="ready"}: hull_startup: first usable shell frame first_usable_frame_ms=243.5 runtime_result="ready""#;
        assert_eq!(
            parse_first_usable_frame(ready).expect("parse ready frame"),
            Some((243.5, false))
        );
        let retryable_error = r#"2026-11-24T10:36:24.279204Z  INFO cold_launch_to_first_usable_frame{first_usable_frame_ms=91.25 runtime_result="retryable_error"}: hull_startup: first usable shell frame first_usable_frame_ms=91.25 runtime_result="retryable_error""#;
        assert_eq!(
            parse_first_usable_frame(retryable_error).expect("parse retryable error frame"),
            Some((91.25, true))
        );
        assert_eq!(
            parse_first_usable_frame("unrelated diagnostic output").expect("ignore unrelated log"),
            None
        );
    }
}
