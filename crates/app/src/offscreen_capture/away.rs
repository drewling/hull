use crate::away::{AwayView, Returned};
use gpui::{App, BorrowAppContext as _};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scenario {
    Loading,
    Failed,
    MoreAvailable,
    MoreLoading,
    Partial,
}

pub(crate) fn initialize(view: &mut AwayView, cx: &mut App) -> bool {
    let scenario = cx
        .try_global::<super::CaptureScenario>()
        .and_then(|scenario| scenario.away);
    view.focus_done_pending = false;
    if !matches!(scenario, Some(Scenario::Loading | Scenario::Failed)) {
        return false;
    }
    cx.update_global::<super::CaptureScenario, _>(|scenario, _| scenario.away = None);
    view.returned = if scenario == Some(Scenario::Loading) {
        Returned::Loading
    } else {
        Returned::Checked
    };
    view.briefing_failed = scenario == Some(Scenario::Failed);
    true
}
