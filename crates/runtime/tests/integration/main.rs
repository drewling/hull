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

async fn eventually(timeout: std::time::Duration, mut ready: impl FnMut() -> bool) -> bool {
    tokio::time::timeout(timeout, async {
        // Orphaned grandchildren have no Child handle or completion channel in this process.
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(10));
        while !ready() {
            interval.tick().await;
        }
    })
    .await
    .is_ok()
}
