use std::{io, process::ExitStatus, time::Duration};

use process_wrap::tokio::{ChildWrapper, CommandWrap, CreationFlags, JobObject, KillOnDrop};
use tokio::process::Command as TokioCommand;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use super::{ProcessScope, ProcessSpawnError};

pub(super) type ProcessChild = Box<dyn ChildWrapper>;

pub(super) fn spawn_sanitized_process(
    mut command: TokioCommand,
    environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    scope: ProcessScope<'_>,
) -> Result<ProcessChild, ProcessSpawnError> {
    if let ProcessScope::Run { authority, context } = scope
        && !authority.permits(context)
    {
        return Err(ProcessSpawnError::Unauthorized);
    }

    command.env_clear().envs(environment);
    let mut wrapped = CommandWrap::from(command);
    // The tool streams output through pipes. A console window can take focus from Hull's Stop button.
    wrapped.wrap(CreationFlags(CREATE_NO_WINDOW));
    wrapped.wrap(KillOnDrop);
    wrapped.wrap(JobObject);
    wrapped.spawn().map_err(|_| ProcessSpawnError::Failed)
}

/// Wait only for the leader here. The shared runner applies its established descendant cleanup
/// policy after observing leader exit, then uses JobObjectChild::wait to await an empty job.
pub(super) async fn wait_for_leader(child: &mut ProcessChild) -> io::Result<ExitStatus> {
    child.inner_mut().wait().await
}

/// Terminate the complete owned job and await the wrapper's leader-plus-empty-job wait.
/// A timeout or wait error is deliberately reported as incomplete cleanup.
pub(super) async fn terminate_process_group(child: &mut ProcessChild, _process_id: u32) -> bool {
    if let Err(error) = child.start_kill() {
        tracing::warn!(kind = ?error.kind(), "could not terminate Windows process job");
    }
    match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
        Ok(Ok(_)) => true,
        Ok(Err(error)) => {
            tracing::warn!(kind = ?error.kind(), "could not wait for Windows process job to empty");
            false
        }
        Err(_) => {
            tracing::warn!("timed out waiting for Windows process job to empty");
            false
        }
    }
}
