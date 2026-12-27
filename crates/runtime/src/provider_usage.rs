use hull_core::{AttemptId, ResponseUsage, RunId, Scope, SeatId, TokenUsage};

use super::{Runtime, calculate_usage_cost};

/// Which provider response a usage row belongs to.
#[derive(Clone, Copy)]
pub(crate) struct ResponseSource<'a> {
    pub run: RunId,
    pub attempt: AttemptId,
    pub seat: SeatId,
    /// None for the Hull lead, whose usage belongs to no project.
    pub scope: Option<Scope>,
    pub provider: &'a str,
    pub model: &'a str,
}

impl Runtime {
    /// Writes one provider response's usage. A failed write is logged, not fatal: usage is
    /// bookkeeping and the turn's outcome must not depend on it. `None` means the provider
    /// reported nothing, which is stored as zero tokens with an unknown cost.
    pub(crate) async fn record_response_usage(
        &self,
        source: ResponseSource<'_>,
        tokens: Option<TokenUsage>,
    ) {
        let cost_microusd = tokens
            .and_then(|tokens| calculate_usage_cost(source.provider, source.model, tokens))
            .map(|cost| cost.micros);
        let usage = ResponseUsage {
            run: source.run,
            attempt: source.attempt,
            seat: source.seat,
            project: source.scope.as_ref().map(Scope::project),
            mission: source.scope.and_then(|scope| scope.mission()),
            model: source.model.to_owned(),
            tokens: tokens.unwrap_or_default(),
            cost_microusd,
        };
        if let Err(error) = self
            .store_call(move |store| store.record_usage(&usage))
            .await
        {
            tracing::warn!(error = %error, "could not record provider usage");
        }
    }
}
