use super::RuntimeProjectData;

pub(crate) fn create_routed_question(
    data: &RuntimeProjectData,
) -> hull_runtime::AnswerDecisionInput {
    super::decisions::tests::create_routed_question(data)
}
