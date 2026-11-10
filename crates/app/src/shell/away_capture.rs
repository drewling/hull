use hull_core::{
    ArtifactRef, AwayInterval, AwayIntervalEnd, AwayIntervalId, AwayPolicyRevision, BriefingItem,
    BriefingKind, ContentHash, EventCursor, EventId, ProjectId, ProjectRelativePath, Timestamp,
};

#[cfg_attr(
    not(feature = "offscreen-capture"),
    allow(
        dead_code,
        reason = "Additional Away scenarios are constructed by the offscreen capture feature."
    )
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AwayCaptureScenario {
    Rows,
    Loading,
    Empty,
    None,
    Failed,
    Partial,
    Long,
}

impl AwayCaptureScenario {
    #[cfg(feature = "offscreen-capture")]
    pub(super) fn from_env() -> Option<Self> {
        match std::env::var("HULL_AWAY_CAPTURE").as_deref() {
            Ok("rows") => Some(Self::Rows),
            Ok("loading") => Some(Self::Loading),
            Ok("empty") => Some(Self::Empty),
            Ok("none") => Some(Self::None),
            Ok("failed") => Some(Self::Failed),
            Ok("partial") => Some(Self::Partial),
            Ok("long") => Some(Self::Long),
            _ => None,
        }
    }

    #[cfg_attr(
        not(feature = "offscreen-capture"),
        allow(
            dead_code,
            reason = "Only offscreen capture uses interval availability to seed the fixture."
        )
    )]
    pub(super) const fn has_interval(self) -> bool {
        !matches!(self, Self::Loading | Self::None | Self::Failed)
    }

    pub(super) const fn has_long_reference(self) -> bool {
        matches!(self, Self::Long)
    }
}

#[cfg_attr(
    not(feature = "offscreen-capture"),
    allow(
        dead_code,
        reason = "Only offscreen capture builds Away fixtures; tests use rows()."
    )
)]
pub(super) struct AwayCaptureData {
    pub(super) interval: AwayInterval,
    pub(super) project: ProjectId,
    #[cfg_attr(
        not(feature = "offscreen-capture"),
        allow(
            dead_code,
            reason = "Only offscreen capture consumes seeded Away briefing rows."
        )
    )]
    pub(super) items: Vec<BriefingItem>,
}

#[cfg_attr(
    not(feature = "offscreen-capture"),
    allow(
        dead_code,
        reason = "Only offscreen capture builds Away fixtures; tests use rows()."
    )
)]
impl AwayCaptureData {
    pub(super) fn new(scenario: AwayCaptureScenario) -> Option<Self> {
        let project = ProjectId::new();
        let interval_id = AwayIntervalId::new();
        let started_at = fixed_timestamp("2026-10-29T09:00:00Z")?;
        let returned_at = fixed_timestamp("2026-10-29T17:30:00Z")?;
        let interval = AwayInterval {
            id: interval_id,
            policy_revision: AwayPolicyRevision::FIRST,
            started_at,
            start_cursor: EventCursor::new(1),
            ended: Some(AwayIntervalEnd {
                returned_at,
                end_cursor: EventCursor::new(40),
                policy_revision: AwayPolicyRevision::FIRST,
            }),
        };
        let items = rows(
            project,
            match scenario {
                AwayCaptureScenario::Long => 0..30,
                AwayCaptureScenario::Rows => 0..5,
                AwayCaptureScenario::Partial => 0..4,
                _ => 0..0,
            },
        );
        Some(Self {
            interval,
            project,
            items,
        })
    }
}

pub(super) fn rows(project: ProjectId, indices: std::ops::Range<usize>) -> Vec<BriefingItem> {
    indices.map(|index| capture_item(index, project)).collect()
}

#[cfg_attr(
    not(feature = "offscreen-capture"),
    allow(
        dead_code,
        reason = "Only offscreen capture builds Away fixtures; tests use rows()."
    )
)]
fn fixed_timestamp(value: &str) -> Option<Timestamp> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| Timestamp::from_utc(value.with_timezone(&chrono::Utc)))
}

fn capture_item(index: usize, project: ProjectId) -> BriefingItem {
    let kind = match index % 5 {
        0 => BriefingKind::WorkCompleted,
        1 => BriefingKind::Failure,
        2 => BriefingKind::Uncertain,
        3 => BriefingKind::Waiting,
        _ => BriefingKind::Blocked,
    };
    let evidence_count = match index {
        0 => 1,
        1 => 2,
        _ => 0,
    };
    let evidence = (0..evidence_count)
        .filter_map(|evidence_index| {
            let path = ProjectRelativePath::new(format!(
                "docs/capture-evidence-{index}-{evidence_index}.md"
            ))
            .ok()?;
            let hash_value = index.saturating_mul(2).saturating_add(evidence_index);
            let content_hash = ContentHash::new(format!("{hash_value:064x}")).ok()?;
            Some(ArtifactRef {
                path,
                content_hash,
                media_type: Some("text/markdown".to_owned()),
            })
        })
        .collect();
    BriefingItem {
        event: EventId::new(),
        cursor: EventCursor::new(u64::try_from(index + 1).unwrap_or(u64::MAX)),
        project,
        kind,
        task: (index != 0).then(hull_core::TaskId::new),
        decision: (index == 3).then(hull_core::DecisionId::new),
        run: matches!(index % 5, 0 | 1 | 4).then(hull_core::RunId::new),
        evidence,
        tool_activity: Vec::new(),
        summary: None,
        detail: None,
        reason: match kind {
            BriefingKind::WorkCompleted => Some(
                "The Lead asked for a verified result after the invoice calculation failed at the boundary."
                    .to_owned(),
            ),
            BriefingKind::Waiting => {
                Some("The next step needs a response from the project owner.".to_owned())
            }
            BriefingKind::Blocked => {
                Some("A project decision is required to continue safely.".to_owned())
            }
            _ => None,
        },
    }
}
