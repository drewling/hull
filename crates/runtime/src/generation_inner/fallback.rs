use crate::{Route, Runtime, RuntimeError};
use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunId};

pub(super) async fn advance(
    runtime: &Runtime,
    run: RunId,
    previous: &Route,
    next: &Route,
    failure: &str,
) -> Result<AttemptId, RuntimeError> {
    let notice = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: format!(
                "Provider route {} failed ({failure}) before output or tool dispatch. Continuing on {} ({}).",
                previous.id.as_str(),
                next.id.as_str(),
                next.model,
            ),
        }],
    );
    let route_id = next.id.as_str().to_owned();
    let model = next.model.clone();
    let attempt = runtime
        .store_call(move |store| store.switch_route(run, &route_id, &model, notice))
        .await?;
    runtime.inner.tool_activity.set_attempt(run, attempt);
    Ok(attempt)
}
