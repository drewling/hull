use super::{DecisionReadScope, canonical_projects, load_decision_record, validate_read_context};
use crate::{Store, StoreError};
use hull_core::user_profile::{UserCorrection, UserCorrectionOutcome};
use hull_core::{
    Actor, AnswerOrigin, DecisionRecord, DecisionResponseKind, DecisionResponsePayload,
    DecisionState, DecisionValue, USER_PROFILE_MAX_BYTES,
};
use rusqlite::TransactionBehavior;

impl Store {
    /// Records an explicit user correction without changing or replaying the original answer.
    ///
    /// # Errors
    /// Rejects invalid scope, stale profile revisions and non-automatic answers. A stale revision
    /// does not establish whether an earlier call committed.
    pub fn record_user_correction(
        &self,
        scope: DecisionReadScope<'_>,
        correction: &UserCorrection,
    ) -> Result<UserCorrectionOutcome, StoreError> {
        if correction.text.trim().is_empty() {
            return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
        }
        if correction.text.len() > USER_PROFILE_MAX_BYTES {
            return Ok(UserCorrectionOutcome::InsufficientSpace);
        }
        let projects = canonical_projects(scope.authorized_projects, scope.include_host)?;
        if scope
            .project
            .map_or(!scope.include_host, |project| !projects.contains(&project))
        {
            return Err(StoreError::Decision(crate::DecisionErrorKind::NotFound));
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_read_context(&transaction, &projects)?;
            let record = load_decision_record(&transaction, scope.project, correction.decision)?;
            let Some(evidence) = correction_evidence(&record, correction)? else {
                return Ok(UserCorrectionOutcome::InsufficientSpace);
            };
            let (enabled, revision): (bool, i64) = transaction.query_row(
                "SELECT learning_enabled,revision FROM user_profile WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if u64::try_from(revision).ok() != Some(correction.profile_revision) {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            if !enabled {
                transaction.commit()?;
                return Ok(UserCorrectionOutcome::LearningPaused);
            }
            match crate::user_profile::record_explicit_correction(
                &transaction,
                hull_core::ProfileEvidenceSource::Override(correction.decision),
                &evidence,
            ) {
                Ok(()) => {}
                Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded)) => {
                    return Ok(UserCorrectionOutcome::InsufficientSpace);
                }
                Err(error) => return Err(error),
            }
            transaction.commit()?;
            Ok(UserCorrectionOutcome::Recorded)
        })
    }
}

// This builds complete, explicitly separated untrusted context; the profile budget, not a
// per-field limit, determines whether it can be retained.
fn correction_evidence(
    record: &DecisionRecord,
    correction: &UserCorrection,
) -> Result<Option<String>, StoreError> {
    let request = &record.snapshot.request;
    let Some(answer) = record.answer.as_ref().filter(|answer| {
        answer.decision == correction.decision
            && answer.actor == Actor::System
            && matches!(answer.origin, AnswerOrigin::Automatic { .. })
    }) else {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    };
    if request.id != correction.decision || request.state != DecisionState::Answered {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    let option = request
        .response_options
        .iter()
        .find(|option| option.id == answer.selected_option)
        .ok_or(StoreError::Decision(
            crate::DecisionErrorKind::InvalidPayload,
        ))?;
    let (kind, payload_bytes) = match &answer.payload {
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text(value),
        } => (DecisionResponseKind::Choose, value.len()),
        DecisionResponsePayload::Reject { reason } => (
            DecisionResponseKind::Reject,
            reason.as_ref().map_or(0, String::len),
        ),
        DecisionResponsePayload::ResolveBlock { answer } => {
            (DecisionResponseKind::ResolveBlock, answer.len())
        }
        DecisionResponsePayload::Approve => (DecisionResponseKind::Approve, 0),
        DecisionResponsePayload::Defer { .. } => (DecisionResponseKind::Defer, 0),
    };
    if option.response != kind {
        return Err(StoreError::Decision(
            crate::DecisionErrorKind::InvalidPayload,
        ));
    }
    let raw_bytes = [
        request.question.len(),
        option.label.len(),
        payload_bytes,
        correction.text.len(),
    ]
    .into_iter()
    .try_fold(0usize, usize::checked_add);
    if raw_bytes.is_none_or(|bytes| bytes > USER_PROFILE_MAX_BYTES) {
        return Ok(None);
    }
    let evidence = serde_json::to_string(&serde_json::json!({
        "question": request.question,
        "automatic_answer": { "option": option.label, "payload": answer.payload },
        "user_correction": correction.text,
    }))?;
    Ok((evidence.len() <= USER_PROFILE_MAX_BYTES).then_some(evidence))
}
