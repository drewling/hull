//! In-place updates: checks GitHub Releases, downloads the signed build, waits for agents to
//! finish, swaps the bundle and relaunches. The About window and the launch toast read this one
//! model; `hull_runtime::update` does the work.

use std::{sync::Arc, time::Duration};

use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity,
};
use hull_runtime::{
    ShutdownMode,
    update::{self, AvailableUpdate, DownloadProgress},
};

use crate::{
    runtime_data::{RuntimeHost, RuntimeHostData},
    save_drafts_and_quit,
    shell::RuntimeHostGlobal,
};

/// Longest wait between About repaints while the archive downloads.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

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
    /// Why the last check or install failed; shown in About while the phase is `Failed`.
    error: Option<String>,
    update: Option<AvailableUpdate>,
    /// Archive bytes received while the phase is `Downloading`.
    progress: DownloadProgress,
    task: Option<Task<()>>,
}

/// Release tags read `v0.1.0-alpha.6`; people read `0.1.0-alpha.6`.
pub(crate) fn display_version(tag: &str) -> &str {
    tag.trim_prefix('v')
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
            error: None,
            update: None,
            progress: DownloadProgress::default(),
            task: None,
        }
    }

    pub(crate) fn current(&self) -> Option<&'static str> {
        self.current
    }

    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn update(&self) -> Option<&AvailableUpdate> {
        self.update.as_ref()
    }

    pub(crate) fn progress(&self) -> DownloadProgress {
        self.progress
    }

    fn set_phase(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.phase = phase;
        cx.notify();
    }

    fn fail(&mut self, error: &str, cx: &mut Context<Self>) {
        tracing::warn!(%error, "update failed");
        self.error = Some(error.to_owned());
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
        if !matches!(
            self.phase,
            Phase::Idle | Phase::UpToDate | Phase::Available | Phase::Failed
        ) {
            return;
        }
        let host = match running_host(cx) {
            Ok(host) => host,
            Err(error) => return self.fail(&error, cx),
        };
        self.update = None;
        self.error = None;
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
        if self.phase != Phase::Available {
            return;
        }
        let host = match running_host(cx) {
            Ok(host) => host,
            Err(error) => return self.fail(&error, cx),
        };
        let Some(runtime_host) = cx
            .try_global::<RuntimeHostGlobal>()
            .map(|host| host.0.clone())
        else {
            return self.fail("Hull is still starting", cx);
        };
        self.error = None;
        self.progress = DownloadProgress::default();
        self.set_phase(Phase::Downloading, cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = install_and_restart(&this, host, runtime_host, found, cx).await {
                this.update(cx, |this, cx| this.fail(&error, cx)).ok();
            }
        }));
    }
}

async fn install_and_restart(
    this: &WeakEntity<Updater>,
    host: RuntimeHostData,
    runtime_host: Arc<RuntimeHost>,
    found: AvailableUpdate,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let (sender, mut receiver) = tokio::sync::watch::channel(DownloadProgress::default());
    // Ends when the download drops its sender.
    cx.spawn({
        let this = this.clone();
        async move |cx| {
            while receiver.changed().await.is_ok() {
                let progress = *receiver.borrow_and_update();
                if this
                    .update(cx, |this, cx| {
                        this.progress = progress;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(PROGRESS_INTERVAL).await;
            }
        }
    })
    .detach();
    let download = host
        .executor()
        .spawn(async move { update::download_update(&found, &sender).await });
    let staged = download
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let mut changes = host.subscribe_changes();
    let mut waiting = false;
    while host.runtime.has_outstanding_work() {
        if !waiting {
            waiting = true;
            this.update(cx, |this, cx| this.set_phase(Phase::WaitingForAgents, cx))
                .map_err(|error| error.to_string())?;
        }
        match changes.recv().await {
            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                return Err(
                    "Hull stopped receiving work updates before the update could install".into(),
                );
            }
        }
    }
    this.update(cx, |this, cx| this.set_phase(Phase::Installing, cx))
        .map_err(|error| error.to_string())?;
    if !cx.update(|cx| {
        cx.global::<crate::quit_warning::QuitWarningState>()
            .begin_shutdown()
    }) {
        return Err("Hull is already quitting".into());
    }
    // Arm the restart before closing admission. The bundle path remains stable across the atomic
    // exchange, so this starts the updated app on success or the current app on a failed swap.
    if let Err(error) = update::relaunch_after_exit(staged.bundle()) {
        cx.update(|cx| {
            cx.global::<crate::quit_warning::QuitWarningState>()
                .cancel_shutdown()
        });
        return Err(error.to_string());
    }
    // Drain, never cancel: a turn admitted since the wait above finishes before the restart.
    // A failed shutdown leaves Runtime open with results it could not save, so Hull stays open
    // and a later quit can retry. Once Runtime has stopped, a failed swap restarts this version.
    if let Err(error) = runtime_host.shutdown(ShutdownMode::Drain).await {
        cx.update(|cx| {
            cx.global::<crate::quit_warning::QuitWarningState>()
                .cancel_shutdown()
        });
        return Err(match error {
            hull_runtime::RuntimeError::ShellCompletionPersistenceLost => {
                "Hull couldn’t save finished background command results, so the update wasn’t \
                 installed. Quit Hull to try saving them again."
                    .to_owned()
            }
            error => error.to_string(),
        });
    }
    if let Err(error) = cx
        .background_spawn(async move { update::install_update(staged) })
        .await
    {
        let error = error.to_string();
        tracing::error!(%error, "update failed before bundle exchange");
        let response = cx.update(|cx| {
            let window = cx
                .active_window()
                .or_else(|| cx.windows().first().copied())?;
            window
                .update(cx, |_, window, cx| {
                    window.prompt(
                        gpui::PromptLevel::Warning,
                        "Hull couldn’t install the update.",
                        Some(&error),
                        &[gpui::PromptButton::new("Restart current version")],
                        cx,
                    )
                })
                .ok()
        });
        if let Some(response) = response {
            let _acknowledgement = response.await;
        }
    }
    save_drafts_and_quit(cx).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn manual_checks_refresh_offers_but_leave_in_flight_updates_alone(
        cx: &mut gpui::TestAppContext,
    ) {
        let updater = cx.new(|_| Updater::new(Some("v0.1.1-beta.18")));
        updater.update(cx, |updater, cx| {
            // Without a runtime host, a check that actually starts reports the startup error.
            for phase in [
                Phase::Available,
                Phase::Failed,
                Phase::Checking,
                Phase::Downloading,
                Phase::WaitingForAgents,
                Phase::Installing,
            ] {
                updater.phase = phase;
                updater.error = None;
                updater.check_now(cx);
                if matches!(phase, Phase::Available | Phase::Failed) {
                    assert_eq!(updater.phase(), Phase::Failed);
                    assert!(updater.error().is_some());
                } else {
                    assert_eq!(updater.phase(), phase);
                    assert!(updater.error().is_none());
                }
            }
        });
    }
}
