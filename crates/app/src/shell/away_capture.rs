use hull_core::{
    ArtifactRef, AwayInterval, AwayIntervalEnd, AwayIntervalId, AwayPolicyRevision, BriefingItem,
    BriefingKind, ContentHash, EventCursor, EventId, ProjectId, ProjectRelativePath, Timestamp,
};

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

    pub(super) const fn has_interval(self) -> bool {
        !matches!(self, Self::Loading | Self::None | Self::Failed)
    }

    pub(super) const fn has_long_reference(self) -> bool {
        matches!(self, Self::Long)
    }
}

pub(super) struct AwayCaptureData {
    pub(super) interval: AwayInterval,
    pub(super) project: ProjectId,
    pub(super) items: Vec<BriefingItem>,
}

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

#[cfg(test)]
mod tests {
    use super::{AwayCaptureData, AwayCaptureScenario};
    use hull_core::BriefingKind;

    #[test]
    fn away_capture_rows_cover_the_review_states_without_runtime_data() {
        let rows = AwayCaptureData::new(AwayCaptureScenario::Rows)
            .map_or_else(Vec::new, |fixture| fixture.items);
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().any(|item| item.kind == BriefingKind::Failure));
        assert!(
            rows.iter()
                .any(|item| { item.kind == BriefingKind::Blocked && item.run.is_some() })
        );
        assert!(rows.iter().any(|item| item.kind == BriefingKind::Uncertain));
        assert!(rows.iter().any(|item| item.decision.is_some()));
        assert!(
            rows.iter()
                .any(|item| item.kind == BriefingKind::WorkCompleted)
        );
        assert!(rows.iter().any(|item| item.evidence.len() == 1));
        assert!(rows.iter().any(|item| item.evidence.len() == 2));

        let long = AwayCaptureData::new(AwayCaptureScenario::Long)
            .map_or(0, |fixture| fixture.items.len());
        assert_eq!(long, 30);

        let empty = AwayCaptureData::new(AwayCaptureScenario::Empty)
            .map_or(usize::MAX, |fixture| fixture.items.len());
        assert_eq!(empty, 0);
        assert!(!AwayCaptureScenario::Failed.has_interval());
    }

    #[test]
    fn away_capture_scenarios_cover_loading_empty_and_partial_states() {
        for scenario in [AwayCaptureScenario::Loading, AwayCaptureScenario::None] {
            assert!(!scenario.has_interval());
            assert!(AwayCaptureData::new(scenario).is_some());
        }
        assert!(AwayCaptureScenario::Partial.has_interval());
        assert!(AwayCaptureData::new(AwayCaptureScenario::Partial).is_some());
    }
}
