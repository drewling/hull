//! Shared diagnostic subscriber setup for Hull executable entry points.
//!
//! Runtime libraries emit tracing spans and events without installing a process-global subscriber.
//! The CLI and desktop app call [`init`] at startup so diagnostics go to stderr and never mix with
//! the CLI's JSON output on stdout.

use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

/// Installs Hull's stderr diagnostics subscriber, respecting `RUST_LOG` when it is valid.
///
/// If another host already installed a subscriber, this is a no-op. The default enables Hull's
/// structured Runtime spans at info level while keeping dependency logs quiet.
pub fn init() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("hull_runtime=info,hull_providers=info,hull_mcp=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_span_events(FmtSpan::CLOSE)
        .try_init();
}
