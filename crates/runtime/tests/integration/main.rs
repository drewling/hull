mod automatic_answer_continuation;
mod away_bridge;
mod decision_continuation;
mod file_tool_acceptance;
mod hull_lead_acceptance;
mod mcp_stdio_acceptance;
mod process_tool_acceptance;
mod project_roster_acceptance;
mod seat_view_facade;
mod user_model_facade;
mod user_model_learning;

async fn eventually(
    timeout: std::time::Duration,
    mut condition: impl FnMut() -> bool,
) -> Result<(), tokio::time::error::Elapsed> {
    tokio::time::timeout(timeout, async {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(10));
        loop {
            interval.tick().await;
            if condition() {
                break;
            }
        }
    })
    .await
}
