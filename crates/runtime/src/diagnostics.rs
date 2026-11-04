//! Shared diagnostic subscriber setup for Hull executable entry points.
//!
//! Runtime libraries emit tracing spans and events without installing a process-global subscriber.
//! The CLI and desktop app call [`init`] at startup so diagnostics go to stderr and never mix with
//! the CLI's JSON output on stdout.

use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

const DEFAULT_FILTER: &str = "hull_runtime=info,hull_providers=info,hull_mcp=info,hull_app::shell::runtime_data::bootstrap::work_start_error=info";

/// Installs Hull's stderr diagnostics subscriber, respecting `RUST_LOG` when it is valid.
///
/// If another host already installed a subscriber, this is a no-op. The default enables structured
/// Runtime diagnostics and redacted New Work failure events while keeping other logs quiet.
pub fn init() {
    init_with_default(DEFAULT_FILTER);
}

/// Installs CLI diagnostics with quieter defaults for one-shot pipe mode.
///
/// A valid `RUST_LOG` remains authoritative. Without one, pipe mode emits errors only unless
/// verbose output is requested.
pub fn init_for_cli(pipe_mode: bool, verbose: bool) {
    let default_filter = if pipe_mode && !verbose {
        "error"
    } else {
        DEFAULT_FILTER
    };
    init_with_default(default_filter);
}

fn init_with_default(default_filter: &str) {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_span_events(FmtSpan::CLOSE)
        .try_init();
}
