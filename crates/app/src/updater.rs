//! In-place updates: checks GitHub Releases, downloads the signed build, waits for agents to
//! finish, swaps the bundle and relaunches. The About window and the launch toast read this one
//! model; `hull_runtime::update` does the work.

use std::time::Duration;

use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity,
};
use hull_runtime::{
    ShutdownMode,
    update::{self, AvailableUpdate},
};

use crate::{runtime_data::RuntimeHostData, shell::RuntimeHostGlobal};

/// How often to look for active work to end once an update is downloaded.
const ACTIVE_WORK_POLL: Duration = Duration::from_secs(2);

pub(crate) struct UpdaterGlobal(pub(crate) Entity<Updater>);

impl Global for UpdaterGlobal {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    WaitingForAgents,
    Installing,
    Failed,
}

pub(crate) enum UpdaterEvent {
    /// The check at launch found this release.
    Available(String),
}

impl EventEmitter<UpdaterEvent> for Updater {}

pub(crate) struct Updater {
    /// Release tag of the running build; `None` for a development build, which never updates.
    current: Option<&'static str>,
    phase: Phase,
    update: Option<AvailableUpdate>,
    task: Option<Task<()>>,
}

/// Release tags read `v0.1.0-alpha.6`; people read `0.1.0-alpha.6`.
pub(crate) fn display_version(tag: &str) -> &str {
    tag.strip_prefix('v').unwrap_or(tag)
}

fn running_host(cx: &App) -> Result<RuntimeHostData, String> {
    cx.try_global::<RuntimeHostGlobal>()
        .map(|global| global.0.data())
        .ok_or_else(|| "Hull is still starting".to_owned())
}

impl Updater {
    pub(crate) fn new(current: Option<&'static str>) -> Self {
        Self {
            current,
            phase: Phase::Idle,
            update: None,
            task: None,
        }
    }

    pub(crate) fn current(&self) -> Option<&'static str> {
        self.current
    }

    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    pub(crate) fn update(&self) -> Option<&AvailableUpdate> {
        self.update.as_ref()
    }

    fn set_phase(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.phase = phase;
        cx.notify();
    }

    fn fail(&mut self, error: &str, cx: &mut Context<Self>) {
        tracing::warn!(%error, "update failed");
        self.set_phase(Phase::Failed, cx);
    }

    /// Looks once, quietly, and announces a newer release. Failures stay silent.
    pub(crate) fn check_at_launch(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Idle {
            self.check(true, cx);
        }
    }

    pub(crate) fn check_now(&mut self, cx: &mut Context<Self>) {
        self.check(false, cx);
    }

    fn check(&mut self, at_launch: bool, cx: &mut Context<Self>) {
        let Some(current) = self.current else { return };
        if !matches!(self.phase, Phase::Idle | Phase::UpToDate | Phase::Failed) {
            return;
        }
        let host = match running_host(cx) {
            Ok(host) => host,
            Err(error) => return self.fail(&error, cx),
        };
        self.update = None;
        self.set_phase(Phase::Checking, cx);
        let check = host.executor().spawn(update::check_for_update(current));
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = match check.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |this, cx| match result {
                Ok(None) => this.set_phase(Phase::UpToDate, cx),
                Ok(Some(found)) => {
                    if at_launch {
                        cx.emit(UpdaterEvent::Available(found.version.clone()));
                    }
                    this.update = Some(found);
                    this.set_phase(Phase::Available, cx);
                }
                Err(error) if at_launch => {
                    tracing::warn!(%error, "launch update check failed");
                    this.set_phase(Phase::Idle, cx);
                }
                Err(error) => this.fail(&error, cx),
            })
            .ok();
        }));
    }

    /// Downloads the found update, waits for active work to finish, installs and restarts.
    pub(crate) fn install(&mut self, cx: &mut Context<Self>) {
        let Some(found) = self.update.clone() else {
            return;
        };
        if !matches!(self.phase, Phase::Available | Phase::Failed) {
            return;
        }
        let host = match running_host(cx) {
            Ok(host) => host,
            Err(error) => return self.fail(&error, cx),
        };
        self.set_phase(Phase::Downloading, cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = install_and_restart(&this, host, found, cx).await {
                this.update(cx, |this, cx| this.fail(&error, cx)).ok();
            }
        }));
    }
}

async fn install_and_restart(
    this: &WeakEntity<Updater>,
    host: RuntimeHostData,
    found: AvailableUpdate,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let download = host
        .executor()
        .spawn(async move { update::download_update(&found).await });
    let staged = download
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let mut waiting = false;
    while host.runtime.has_active_runs() {
        if !waiting {
            waiting = true;
            this.update(cx, |this, cx| this.set_phase(Phase::WaitingForAgents, cx))
                .map_err(|error| error.to_string())?;
        }
        cx.background_executor().timer(ACTIVE_WORK_POLL).await;
    }
    this.update(cx, |this, cx| this.set_phase(Phase::Installing, cx))
        .map_err(|error| error.to_string())?;
    // Arm the restart before closing admission. The bundle path remains stable across the atomic
    // exchange, so this starts the updated app on success or the current app on a failed swap.
    update::relaunch_after_exit(staged.bundle()).map_err(|error| error.to_string())?;
    // Draining closes the operation admission gate before the live bundle changes.
    // The preceding poll is only for the "waiting" affordance; it cannot safely
    // decide that no work can begin after it returns.
    let runtime = host.runtime.clone();
    let drain = host
        .executor()
        .spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
        .await
        .map_err(|error| error.to_string())
        .and_then(|result| result.map_err(|error| error.to_string()));
    if let Err(error) = drain {
        return quit_after_armed_relaunch(cx, error);
    }
    if let Err(error) = cx
        .background_spawn(async move { update::install_update(staged) })
        .await
    {
        // The restart helper was armed while the runtime was still live. Quit so it can reopen
        // the unchanged bundle instead of exposing a Retry action on a drained runtime.
        return quit_after_armed_relaunch(cx, error.to_string());
    }
    cx.update(|cx| cx.quit());
    Ok(())
}

/// A helper is already waiting to restart the bundle. Quit instead of leaving an app window whose
/// runtime has stopped accepting work.
fn quit_after_armed_relaunch(cx: &mut AsyncApp, error: String) -> Result<(), String> {
    tracing::error!(%error, "update failed after arming relaunch; restarting current version");
    cx.update(|cx| cx.quit());
    Ok(())
}
