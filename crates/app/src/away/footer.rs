#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayFooterStatus {
    Loading,
    Present,
    Away,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwayBriefingState {
    Hidden,
    Available,
}

impl AwayFooterStatus {
    pub(crate) const fn accessible_label(self) -> &'static str {
        match self {
            Self::Away => "I'm away, on",
            Self::Present => "I'm away, off",
            Self::Loading => "I'm away, status loading",
            Self::Unavailable => "I'm away, status unavailable",
        }
    }

    pub(crate) const fn tooltip(self) -> &'static str {
        match self {
            Self::Away => {
                "Away mode is on. Hull may answer ordinary blocked decisions. Turn off when you return."
            }
            Self::Present => "Turn on Away mode to let Hull answer ordinary blocked decisions.",
            Self::Loading => "Loading Away status",
            Self::Unavailable => "Away status is unavailable",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AwayFooterState {
    pub(crate) status: AwayFooterStatus,
    pub(crate) busy: bool,
    pub(crate) briefing: AwayBriefingState,
}

pub(crate) fn briefing_copy() -> (&'static str, &'static str, &'static str) {
    (
        "Briefing",
        "Open latest Away briefing",
        "While you were away",
    )
}
