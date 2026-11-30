use crate::away::{AwayView, Returned};
use gpui::{BorrowAppContext as _, Context};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scenario {
    Loading,
    Failed,
    Partial,
}

pub(crate) fn initialize(view: &mut AwayView, cx: &mut Context<AwayView>) -> bool {
    let scenario = cx
        .try_global::<super::CaptureScenario>()
        .and_then(|scenario| scenario.away);
    if !matches!(scenario, Some(Scenario::Loading | Scenario::Failed)) {
        return false;
    }
    cx.update_global::<super::CaptureScenario, _>(|scenario, _| scenario.away = None);
    view.returned = if scenario == Some(Scenario::Loading) {
        Returned::Loading
    } else {
        Returned::Checked
    };
    if scenario == Some(Scenario::Failed) {
        view.fail_briefing(cx);
    }
    true
}
