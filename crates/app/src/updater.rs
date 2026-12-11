//! In-place updates: checks GitHub Releases, downloads the signed build, waits for agents to
//! finish, swaps the bundle and relaunches. The About window and the launch toast read this one
//! model; `hull_runtime::update` does the work.

use std::time::Duration;

use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity,
};
#[cfg(all(windows, feature = "offscreen-capture"))]
use hull_runtime::update::VersionNotes;
use hull_runtime::{
    ShutdownMode,
    update::{self, AvailableUpdate, DownloadProgress},
};

use crate::{runtime_data::RuntimeHostData, shell::RuntimeHostGlobal};

/// How often to look for active work to end once an update is downloaded.
const ACTIVE_WORK_POLL: Duration = Duration::from_secs(2);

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
    #[cfg(windows)]
    managed_install: bool,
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
        #[cfg(all(windows, feature = "offscreen-capture"))]
        let current = if windows_fixture_enabled() {
            Some("v0.1.0-alpha.10")
        } else {
            current
        };
        let updater = Self {
            current,
            phase: Phase::Idle,
            error: None,
            update: None,
            progress: DownloadProgress::default(),
            task: None,
            #[cfg(windows)]
            managed_install: update::windows_transaction::managed_install_available(),
        };
        #[cfg(all(windows, feature = "offscreen-capture"))]
        let updater = updater.with_about_reference();
        updater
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

    pub(crate) fn installs(&self, found: &AvailableUpdate) -> bool {
        #[cfg(all(windows, feature = "offscreen-capture"))]
        if self.uses_windows_fixture(found) || about_reference_phase().is_some() {
            return true;
        }
        #[cfg(windows)]
        if self.managed_install && found.is_windows_release() {
            return true;
        }
        found.can_install_in_place()
    }

    #[cfg(all(windows, feature = "offscreen-capture"))]
    fn uses_windows_fixture(&self, found: &AvailableUpdate) -> bool {
        windows_fixture_enabled() && found.version == "v0.1.0-alpha.11"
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
        #[cfg(all(windows, feature = "offscreen-capture"))]
        if about_reference_phase().is_some() {
            return;
        }
        let Some(current) = self.current else { return };
        if !matches!(self.phase, Phase::Idle | Phase::UpToDate | Phase::Failed) {
            return;
        }
        let host = match running_host(cx) {
            Ok(host) => host,
            Err(error) => return self.fail(&error, cx),
        };
        self.update = None;
        self.error = None;
        self.set_phase(Phase::Checking, cx);
        #[cfg(all(windows, feature = "offscreen-capture"))]
        if windows_fixture_enabled() {
            self.apply_check_result(Ok(Some(update::windows_handoff_release())), at_launch, cx);
            return;
        }
        let check = host.executor().spawn(update::check_for_update(current));
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = match check.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |this, cx| {
                this.apply_check_result(result, at_launch, cx)
            })
            .ok();
        }));
    }

    pub(crate) fn apply_check_result(
        &mut self,
        result: Result<Option<AvailableUpdate>, String>,
        at_launch: bool,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(None) => self.set_phase(Phase::UpToDate, cx),
            Ok(Some(found)) => {
                if at_launch {
                    cx.emit(UpdaterEvent::Available(found.version.clone()));
                }
                self.update = Some(found);
                self.set_phase(Phase::Available, cx);
            }
            Err(error) if at_launch => {
                tracing::warn!(%error, "launch update check failed");
                self.set_phase(Phase::Idle, cx);
            }
            Err(error) => self.fail(&error, cx),
        }
    }

    /// Downloads the found update, waits for active work to finish, installs and restarts.
    pub(crate) fn install(&mut self, cx: &mut Context<Self>) {
        #[cfg(all(windows, feature = "offscreen-capture"))]
        if about_reference_phase().is_some() {
            return;
        }
        let Some(found) = self.update.clone() else {
            return;
        };
        if !self.installs(&found) || !matches!(self.phase, Phase::Available | Phase::Failed) {
            return;
        }
        let host = match running_host(cx) {
            Ok(host) => host,
            Err(error) => return self.fail(&error, cx),
        };
        self.error = None;
        self.progress = DownloadProgress::default();
        self.set_phase(Phase::Downloading, cx);
        #[cfg(all(windows, feature = "offscreen-capture"))]
        if self.uses_windows_fixture(&found) {
            self.task = Some(cx.spawn(async move |this, cx| {
                if let Err(error) = install_windows_fixture(&this, host, cx).await {
                    this.update(cx, |this, cx| this.fail(&error, cx)).ok();
                }
            }));
            return;
        }
        #[cfg(windows)]
        if self.managed_install && found.is_windows_release() {
            self.task = Some(cx.spawn(async move |this, cx| {
                if let Err(error) = install_windows_managed(&this, host, found, cx).await {
                    this.update(cx, |this, cx| this.fail(&error, cx)).ok();
                }
            }));
            return;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = install_and_restart(&this, host, found, cx).await {
                this.update(cx, |this, cx| this.fail(&error, cx)).ok();
            }
        }));
    }
}

#[cfg(windows)]
async fn install_windows_managed(
    this: &WeakEntity<Updater>,
    host: RuntimeHostData,
    found: AvailableUpdate,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let data = host
        .data_dir()
        .ok_or_else(|| "Missing Hull data directory".to_owned())?
        .to_owned();
    let handoff = cx
        .background_spawn(async move {
            update::windows_transaction::ManagedHandoff::from_running_install(&data)
        })
        .await
        .map_err(|error| error.to_string())?;
    let install_root = handoff.root().to_owned();
    let (sender, mut receiver) = tokio::sync::watch::channel(DownloadProgress::default());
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
        .spawn(async move { update::stage_windows_update(&found, &install_root, &sender).await });
    let staged = download
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let expected = staged.candidate_hash().clone();
    let profile = handoff.profile().to_owned();
    let working_dir = handoff.working_dir().to_owned();
    let published = cx
        .background_spawn(async move {
            let transaction = update::windows_transaction::Transaction::open_for_profile(
                handoff.root(),
                &profile,
                &working_dir,
            )?;
            transaction.publish_verified_staging(staged)?;
            drop(transaction);
            handoff.prepare(&expected)
        })
        .await
        .map_err(|error| error.to_string())?;
    wait_for_active_work(this, &host, cx).await?;
    this.update(cx, |this, cx| this.set_phase(Phase::Installing, cx))
        .map_err(|error| error.to_string())?;
    let runtime = host.runtime.clone();
    host.executor()
        .spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    published
        .arm_after_drain()
        .map_err(|error| error.to_string())?;
    cx.update(|cx| cx.quit());
    Ok(())
}

#[cfg(all(windows, feature = "offscreen-capture"))]
pub(crate) fn about_reference_phase() -> Option<Phase> {
    match std::env::var("HULL_ABOUT_DESIGN_FIXTURE").as_deref() {
        Ok("available") => Some(Phase::Available),
        Ok("failed") => Some(Phase::Failed),
        _ => None,
    }
}

#[cfg(all(windows, feature = "offscreen-capture"))]
impl Updater {
    fn with_about_reference(mut self) -> Self {
        let Some(phase) = about_reference_phase() else {
            return self;
        };
        let mut release = update::windows_update_fixture();
        release.notes = vec![VersionNotes {
            version: release.version.clone(),
            notes: concat!(
                "- Faster project switching\n",
                "- Fixes seat restore after a restart\n",
                "- Open Reviewer from a handoff message\n",
                "- Test MCP servers from Settings\n",
                "- Edit instructions for every seat\n",
                "- Clearer errors when a provider is offline\n",
                "- Updates check once a day\n",
                "- Fixes a crash when a folder is removed",
            )
            .into(),
        }];
        release.resets_data = true;
        self.current = Some("v0.1.0-alpha.5");
        self.phase = phase;
        self.error =
            (phase == Phase::Failed).then(|| update::UpdateError::Translocated.to_string());
        self.update = Some(release);
        self
    }
}

#[cfg(all(windows, feature = "offscreen-capture"))]
pub(crate) fn windows_fixture_enabled() -> bool {
    std::env::var(update::windows_transaction::WINDOWS_UPDATE_FIXTURE_ENV).as_deref() == Ok("1")
}

#[cfg(all(windows, feature = "offscreen-capture"))]
async fn install_windows_fixture(
    this: &WeakEntity<Updater>,
    host: RuntimeHostData,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let data = host
        .data_dir()
        .ok_or_else(|| "Missing fixture data directory".to_owned())?
        .to_owned();
    let handoff = cx
        .background_spawn(async move {
            update::windows_transaction::FixtureHandoff::from_running_install(&data)?.prepare()
        })
        .await
        .map_err(|error| error.to_string())?;
    wait_for_active_work(this, &host, cx).await?;
    this.update(cx, |this, cx| this.set_phase(Phase::Installing, cx))
        .map_err(|error| error.to_string())?;
    let runtime = host.runtime.clone();
    host.executor()
        .spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    eprintln!("hull: Windows update old runtime drained");
    handoff
        .arm_after_drain()
        .map_err(|error| error.to_string())?;
    cx.update(|cx| cx.quit());
    Ok(())
}

async fn wait_for_active_work(
    this: &WeakEntity<Updater>,
    host: &RuntimeHostData,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let mut waiting = false;
    while host.runtime.has_active_runs() {
        if !waiting {
            waiting = true;
            this.update(cx, |this, cx| this.set_phase(Phase::WaitingForAgents, cx))
                .map_err(|error| error.to_string())?;
        }
        cx.background_executor().timer(ACTIVE_WORK_POLL).await;
    }
    Ok(())
}

async fn install_and_restart(
    this: &WeakEntity<Updater>,
    host: RuntimeHostData,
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
    wait_for_active_work(this, &host, cx).await?;
    this.update(cx, |this, cx| this.set_phase(Phase::Installing, cx))
        .map_err(|error| error.to_string())?;
    // Arm the restart before closing admission. The bundle path remains stable across the atomic
    // exchange, so this starts the updated app on success or the current app on a failed swap.
    update::relaunch_after_exit(staged.bundle()).map_err(|error| error.to_string())?;
    let runtime = host.runtime.clone();
    let install = async {
        host.executor()
            .spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        cx.background_spawn(async move { update::install_update(staged) })
            .await
            .map_err(|error| error.to_string())
    };
    if let Err(error) = install.await {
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
    cx.update(|cx| cx.quit());
    Ok(())
}
