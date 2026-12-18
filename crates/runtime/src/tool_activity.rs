use hull_core::{AttemptId, RunId, ToolCallId};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolActivityPhase {
    /// The run is observed and no tool invocation is active yet.
    Pending,
    /// At least one invocation passed dispatch checks and is in progress.
    Active,
    /// The run reached a terminal outcome.
    Finished,
}

/// Redacted, authoritative tool activity for one run generation.
///
/// Descriptions identify the active tool; skill installation also shows its resolved destination.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolActivitySnapshot {
    pub run: RunId,
    pub attempt: AttemptId,
    pub sequence: u64,
    pub active_call_count: usize,
    /// A known tool or scheduled provider retry. Unknown or overlapping calls have no label.
    pub description: Option<String>,
    pub phase: ToolActivityPhase,
}

struct ActivityState {
    snapshot: ToolActivitySnapshot,
    active_calls: HashMap<ToolCallId, Option<String>>,
    presenter_available: bool,
    pending_presentation: Option<PendingSkillPresentation>,
}

struct PendingSkillPresentation {
    identity: Arc<()>,
    revoked: CancellationToken,
    acknowledged: bool,
}

struct ActivitySession {
    sender: watch::Sender<ToolActivitySnapshot>,
    skill_presentations: mpsc::Sender<SkillInstallPresentation>,
    presenter_ready: watch::Sender<Option<bool>>,
    state: Mutex<ActivityState>,
}

impl ActivitySession {
    fn new(run: RunId, attempt: AttemptId) -> (Self, mpsc::Receiver<SkillInstallPresentation>) {
        let snapshot = ToolActivitySnapshot {
            run,
            attempt,
            sequence: 0,
            active_call_count: 0,
            description: None,
            phase: ToolActivityPhase::Pending,
        };
        let (sender, _) = watch::channel(snapshot.clone());
        let (skill_presentations, receiver) = mpsc::channel(1);
        let (presenter_ready, _) = watch::channel(Some(false));
        (
            Self {
                sender,
                skill_presentations,
                presenter_ready,
                state: Mutex::new(ActivityState {
                    snapshot,
                    active_calls: HashMap::new(),
                    presenter_available: false,
                    pending_presentation: None,
                }),
            },
            receiver,
        )
    }

    fn begin(&self, attempt: AttemptId, call: ToolCallId, description: Option<String>) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished {
            return;
        }
        if state.snapshot.attempt != attempt {
            state.snapshot.attempt = attempt;
            state.active_calls.clear();
            state.snapshot.active_call_count = 0;
            state.snapshot.description = None;
            state.snapshot.phase = ToolActivityPhase::Pending;
            publish(&self.sender, &mut state.snapshot);
        }
        if state.active_calls.contains_key(&call) {
            return;
        }
        state.active_calls.insert(call, description.clone());
        state.snapshot.active_call_count = state.active_calls.len();
        state.snapshot.description = if state.active_calls.len() == 1 {
            description
        } else {
            None
        };
        state.snapshot.phase = ToolActivityPhase::Active;
        publish(&self.sender, &mut state.snapshot);
    }

    fn set_attempt(&self, attempt: AttemptId) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished || state.snapshot.attempt == attempt
        {
            return;
        }
        state.snapshot.attempt = attempt;
        state.active_calls.clear();
        state.snapshot.active_call_count = 0;
        state.snapshot.description = None;
        state.snapshot.phase = ToolActivityPhase::Pending;
        publish(&self.sender, &mut state.snapshot);
    }

    fn end(&self, attempt: AttemptId, call: ToolCallId) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished || state.snapshot.attempt != attempt
        {
            return;
        }
        if state.active_calls.remove(&call).is_none() {
            return;
        }
        state.snapshot.active_call_count = state.active_calls.len();
        state.snapshot.description = if state.active_calls.len() == 1 {
            state.active_calls.values().next().cloned().flatten()
        } else {
            None
        };
        state.snapshot.phase = if state.active_calls.is_empty() {
            ToolActivityPhase::Pending
        } else {
            ToolActivityPhase::Active
        };
        publish(&self.sender, &mut state.snapshot);
    }

    fn finish(&self) {
        let mut state = lock_state(&self.state);
        if state.snapshot.phase == ToolActivityPhase::Finished {
            return;
        }
        state.presenter_available = false;
        self.presenter_ready.send_replace(Some(false));
        if let Some(pending) = &state.pending_presentation
            && !pending.acknowledged
        {
            pending.revoked.cancel();
        }
        state.active_calls.clear();
        state.snapshot.active_call_count = 0;
        state.snapshot.description = None;
        state.snapshot.phase = ToolActivityPhase::Finished;
        publish(&self.sender, &mut state.snapshot);
    }
}

pub(crate) fn description(name: &str) -> Option<&'static str> {
    match name {
        "list_projects" => Some("Listing projects"),
        "add_project" => Some("Adding a project"),
        "project.rename" => Some("Renaming the project"),
        "search_chat_history" => Some("Searching chat history"),
        "project.list_seats" => Some("Listing seats"),
        "project.start_seat_fresh" => Some("Asking for a fresh start"),
        "project.remove_team_object" => Some("Removing a team object"),
        "project.list_active_work" => Some("Checking active work"),
        "project.list_retained_worktrees" => Some("Checking retained worktrees"),
        "project.read_task_result" => Some("Reading a task result"),
        "project.read_work_outcome" => Some("Reading a work outcome"),
        "send_message" => Some("Sending a message"),
        "project.ask_user" => Some("Asking a question"),
        "withdraw_question" => Some("Withdrawing a question"),
        "answer_decision" => Some("Answering a question"),
        "project.read_file" => Some("Reading a file"),
        "project.write_file" | "project.edit" | "project.apply_patch" => Some("Updating files"),
        "project.claim_file" => Some("Claiming a file"),
        "project.grep" | "project.glob" => Some("Searching files"),
        "project.list_dir" => Some("Listing files"),
        "mcp_servers" => Some("Managing MCP servers"),
        _ => None,
    }
}

fn lock_state(state: &Mutex<ActivityState>) -> std::sync::MutexGuard<'_, ActivityState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn publish(sender: &watch::Sender<ToolActivitySnapshot>, snapshot: &mut ToolActivitySnapshot) {
    snapshot.sequence = snapshot.sequence.saturating_add(1);
    sender.send_replace(snapshot.clone());
}

/// A pre-submit watch and bounded call-event subscription. Dropping it unregisters the observer.
pub struct ToolActivitySubscription {
    run: RunId,
    session: Weak<ActivitySession>,
    receiver: watch::Receiver<ToolActivitySnapshot>,
    skill_presentations: Option<mpsc::Receiver<SkillInstallPresentation>>,
    registry: Weak<ToolActivityRegistry>,
}

/// One destination awaiting a rendered-frame acknowledgement, not user approval.
pub struct SkillInstallPresentation {
    destination: String,
    acknowledged: oneshot::Sender<()>,
    session: Weak<ActivitySession>,
    identity: Arc<()>,
}

impl SkillInstallPresentation {
    #[must_use]
    pub fn destination(&self) -> &str {
        &self.destination
    }

    pub fn acknowledge(self) {
        if let Some(session) = self.session.upgrade() {
            let mut state = lock_state(&session.state);
            if let Some(pending) = &mut state.pending_presentation
                && Arc::ptr_eq(&pending.identity, &self.identity)
                && !pending.revoked.is_cancelled()
            {
                pending.acknowledged = self.acknowledged.send(()).is_ok();
            }
        }
    }
}

/// Revokes pending skill presentations when the owning view is no longer eligible.
#[derive(Clone)]
pub struct SkillInstallPresenter(Weak<ActivitySession>);

impl SkillInstallPresenter {
    pub fn set_available(&self, available: bool) {
        if let Some(session) = self.0.upgrade() {
            let mut state = lock_state(&session.state);
            state.presenter_available = available;
            session.presenter_ready.send_replace(Some(available));
            if !available
                && let Some(pending) = &state.pending_presentation
                && !pending.acknowledged
            {
                pending.revoked.cancel();
            }
        }
    }
}

impl ToolActivitySubscription {
    /// The app calls this before dispatch when it will attach the run to a view.
    pub fn expect_skill_install_presenter(&self) {
        if let Some(session) = self.session.upgrade() {
            session.presenter_ready.send_replace(None);
        }
    }

    #[must_use]
    pub fn skill_install_presenter(&self) -> SkillInstallPresenter {
        SkillInstallPresenter(self.session.clone())
    }

    pub fn take_skill_install_presentations(
        &mut self,
    ) -> Option<mpsc::Receiver<SkillInstallPresentation>> {
        self.skill_presentations.take()
    }

    #[must_use]
    pub fn receiver_mut(&mut self) -> &mut watch::Receiver<ToolActivitySnapshot> {
        &mut self.receiver
    }

    #[must_use]
    pub fn snapshot(&self) -> ToolActivitySnapshot {
        self.receiver.borrow().clone()
    }
}

impl Drop for ToolActivitySubscription {
    fn drop(&mut self) {
        if let (Some(registry), Some(session)) = (self.registry.upgrade(), self.session.upgrade()) {
            registry.unregister(self.run, &session);
        }
    }
}

#[derive(Default)]
pub(crate) struct ToolActivityRegistry {
    sessions: Mutex<HashMap<RunId, Arc<ActivitySession>>>,
}

impl ToolActivityRegistry {
    fn session(&self, run: RunId) -> Option<Arc<ActivitySession>> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&run)
            .cloned()
    }

    pub(crate) fn prepare(self: &Arc<Self>, run: RunId) -> Option<ToolActivitySubscription> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if sessions.contains_key(&run) {
            return None;
        }
        let (session, skill_presentations) = ActivitySession::new(run, AttemptId::FIRST);
        let session = Arc::new(session);
        sessions.insert(run, session.clone());
        let receiver = session.sender.subscribe();
        Some(ToolActivitySubscription {
            run,
            session: Arc::downgrade(&session),
            receiver,
            skill_presentations: Some(skill_presentations),
            registry: Arc::downgrade(self),
        })
    }

    pub(crate) fn begin(
        &self,
        run: RunId,
        attempt: AttemptId,
        call: ToolCallId,
        description: Option<String>,
    ) -> Option<ToolActivityGuard> {
        let session = self.session(run)?;
        session.begin(attempt, call, description);
        Some(ToolActivityGuard {
            session,
            attempt,
            call,
        })
    }

    pub(crate) async fn present_skill_install(
        &self,
        run: RunId,
        destination: String,
        cancellation: &CancellationToken,
    ) -> bool {
        let Some(session) = self.session(run) else {
            return false;
        };
        let mut ready = session.presenter_ready.subscribe();
        loop {
            match *ready.borrow_and_update() {
                Some(true) => break,
                Some(false) => return false,
                None => {}
            }
            tokio::select! {
                _ = cancellation.cancelled() => return false,
                result = ready.changed() => if result.is_err() { return false; },
            }
        }
        let (acknowledged, result) = oneshot::channel();
        let revoked = CancellationToken::new();
        let identity = Arc::new(());
        {
            let mut state = lock_state(&session.state);
            if !state.presenter_available || state.pending_presentation.is_some() {
                return false;
            }
            if session
                .skill_presentations
                .try_send(SkillInstallPresentation {
                    destination,
                    acknowledged,
                    session: Arc::downgrade(&session),
                    identity: identity.clone(),
                })
                .is_err()
            {
                return false;
            }
            state.pending_presentation = Some(PendingSkillPresentation {
                identity,
                revoked: revoked.clone(),
                acknowledged: false,
            });
        }
        let pending = SkillPresentationGuard { session, revoked };
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => false,
            _ = pending.revoked.cancelled() => false,
            result = result => result.is_ok() && !pending.revoked.is_cancelled() && !cancellation.is_cancelled(),
        }
    }

    pub(crate) fn set_retry(&self, run: RunId, retry: Option<(u8, std::time::Duration)>) {
        let Some(session) = self.session(run) else {
            return;
        };
        let mut state = lock_state(&session.state);
        if state.snapshot.phase == ToolActivityPhase::Pending {
            state.snapshot.description =
                retry.map(|(number, delay)| format!("Retry {number} after {}s", delay.as_secs()));
            publish(&session.sender, &mut state.snapshot);
        }
    }

    pub(crate) fn set_attempt(&self, run: RunId, attempt: AttemptId) {
        if let Some(session) = self.session(run) {
            session.set_attempt(attempt);
        }
    }

    pub(crate) fn finish(&self, run: RunId) {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&run);
        if let Some(session) = session {
            session.finish();
        }
    }

    fn unregister(&self, run: RunId, session: &Arc<ActivitySession>) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let is_same = sessions
            .get(&run)
            .is_some_and(|registered| Arc::ptr_eq(registered, session));
        if is_same {
            SkillInstallPresenter(Arc::downgrade(session)).set_available(false);
            sessions.remove(&run);
        }
    }

    pub(crate) fn finish_guard(self: &Arc<Self>, run: RunId) -> ToolActivityRunGuard {
        ToolActivityRunGuard {
            registry: self.clone(),
            run,
        }
    }
}

struct SkillPresentationGuard {
    session: Arc<ActivitySession>,
    revoked: CancellationToken,
}

impl Drop for SkillPresentationGuard {
    fn drop(&mut self) {
        lock_state(&self.session.state).pending_presentation = None;
    }
}

pub(crate) struct ToolActivityGuard {
    session: Arc<ActivitySession>,
    attempt: AttemptId,
    call: ToolCallId,
}

impl Drop for ToolActivityGuard {
    fn drop(&mut self) {
        self.session.end(self.attempt, self.call);
    }
}

pub(crate) struct ToolActivityRunGuard {
    registry: Arc<ToolActivityRegistry>,
    run: RunId,
}

impl Drop for ToolActivityRunGuard {
    fn drop(&mut self) {
        self.registry.finish(self.run);
    }
}

#[cfg(test)]
mod tests;
