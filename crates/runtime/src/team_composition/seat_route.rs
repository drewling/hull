//! Picks the model route a new seat starts on, as a user would in the seat model picker.

use super::reads::seat_model_and_effort;
use crate::tools::tool_error;
use crate::{ProjectId, Runtime, RuntimeError, SeatId, ToolOutcome};
use hull_core::SeatModelRoute;
use hull_providers::RouteId;
use tokio_util::sync::CancellationToken;

/// How much reasoning Hull gives a new seat when its creator names no effort. Saved as
/// `seat_preference` in the provider routes file; an explicit choice always wins.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SeatPreference {
    Speed,
    #[default]
    Balanced,
    DeeperReasoning,
}

impl SeatPreference {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Speed => "speed",
            Self::Balanced => "balanced",
            Self::DeeperReasoning => "deeper_reasoning",
        }
    }

    pub(crate) fn from_name(name: Option<&str>) -> Self {
        [Self::Speed, Self::Balanced, Self::DeeperReasoning]
            .into_iter()
            .find(|preference| Some(preference.as_str()) == name)
            .unwrap_or_default()
    }

    /// The level to start on from a model's levels, listed lowest first.
    fn effort(self, levels: &[String]) -> Option<String> {
        let level = match self {
            Self::Speed => levels.first(),
            Self::DeeperReasoning => levels.last(),
            Self::Balanced => levels
                .iter()
                .find(|level| level.as_str() == "medium")
                .or_else(|| levels.get(levels.len().saturating_sub(1) / 2)),
        };
        level.cloned()
    }
}

/// One model for the seats of exactly one of `seats`, `pod` or `team`.
#[derive(serde::Deserialize)]
pub(crate) struct SeatModelChange {
    model: String,
    source: Option<String>,
    effort: Option<String>,
    seats: Option<Vec<String>>,
    pod: Option<String>,
    #[serde(default)]
    team: bool,
}

pub(crate) struct ModelChoice {
    pub(crate) model: String,
    source_route: RouteId,
    /// Effort levels the provider catalog lists for this model; none means no override is offered.
    pub(crate) efforts: Vec<String>,
    pub(crate) context_window_tokens: Option<u32>,
    pub(crate) max_output_tokens: Option<u32>,
    pub(crate) accepts_images: Option<bool>,
}

impl ModelChoice {
    pub(crate) fn source(&self) -> &str {
        self.source_route.as_str()
    }

    /// The effort a seat gets on this model when its creator names none.
    pub(crate) fn default_effort(&self, preference: SeatPreference) -> Option<String> {
        preference.effort(&self.efforts)
    }
}

impl Runtime {
    /// Models in the last recorded catalog of `route`; empty when none is saved.
    pub(crate) async fn recorded_models(
        &self,
        route: &RouteId,
    ) -> Result<Vec<hull_providers::ProviderModel>, RuntimeError> {
        Ok(
            match self
                .cached_route_models(route.clone())
                .await?
                .map(|cached| cached.outcome)
            {
                Some(crate::RouteModelDiscovery::Complete { models }) => models,
                _ => Vec::new(),
            },
        )
    }

    /// Models a seat can use: each signed-in account's own model and its last recorded catalog,
    /// first account first. `current` adds its model when that list does not have it.
    async fn seat_model_choices(
        &self,
        registry: &crate::RouteRegistry,
        current: Option<&SeatModelRoute>,
    ) -> Result<Vec<ModelChoice>, RuntimeError> {
        let Some(settings) = registry.host_settings.as_ref() else {
            return Ok(Vec::new());
        };
        let mut choices: Vec<ModelChoice> = Vec::new();
        for account in &settings.route_summaries {
            if !signed_in_and_resolvable(registry, account) {
                continue;
            }
            let recorded = self.recorded_models(&account.id).await?;
            let in_use = current
                .filter(|current| current.account == account.id.as_str())
                .map(|current| current.model.as_str())
                .filter(|model| !model.is_empty());
            let models = std::iter::once(account.model.as_str())
                .chain(in_use)
                .chain(recorded.iter().map(|model| model.id.as_str()));
            for id in models {
                if choices
                    .iter()
                    .any(|choice| choice.model == id && choice.source_route == account.id)
                {
                    continue;
                }
                let listed = recorded.iter().find(|model| model.id == id);
                choices.push(ModelChoice {
                    model: id.to_owned(),
                    source_route: account.id.clone(),
                    efforts: listed
                        .filter(|_| account.supports_effort)
                        .map(|model| model.supported_efforts.clone())
                        .unwrap_or_default(),
                    context_window_tokens: listed.and_then(|model| model.context_window_tokens),
                    max_output_tokens: listed.and_then(|model| model.max_output_tokens),
                    accepts_images: listed.and_then(|model| model.accepts_images),
                });
            }
        }
        Ok(choices)
    }

    /// Models a seat can be created with, with source and effort levels, for agents choosing one.
    pub(crate) async fn seat_model_options(&self) -> Result<Vec<ModelChoice>, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        self.seat_model_choices(&registry, None).await
    }

    /// Refreshes one signed-in account's provider catalog for an explicit staffing request.
    pub(crate) async fn refresh_seat_model_source(
        &self,
        source: RouteId,
        cancellation: CancellationToken,
    ) -> Result<crate::RouteModels, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let eligible = registry.host_settings.as_ref().is_some_and(|settings| {
            settings
                .route_summaries
                .iter()
                .any(|route| route.id == source && signed_in_and_resolvable(&registry, route))
        });
        if !eligible {
            return Err(RuntimeError::SeatModelRouteUnavailable);
        }
        let mut result = self
            .discover_route_models(source.clone(), cancellation)
            .await?;
        // Discovery can succeed even when the list used to create seats could not be saved.
        if let crate::RouteModelDiscovery::Complete { models } = &result.outcome
            && self.recorded_models(&source).await?.as_slice() != models
        {
            result.outcome = crate::RouteModelDiscovery::Failed {
                reason: "Hull couldn't save the refreshed model list. The choices below may be outdated.".into(),
                retryable: true,
            };
        }
        Ok(result)
    }

    /// Saves one model for existing seats, as the seat model picker does. Everything is checked
    /// before the first write; a seat keeps its effort when the new model offers it.
    pub(crate) async fn set_seat_models(
        &self,
        project: ProjectId,
        change: SeatModelChange,
        cancellation: &CancellationToken,
    ) -> ToolOutcome {
        let unavailable =
            |error: RuntimeError| tool_error("seat_model_unavailable", error.to_string());
        let SeatModelChange {
            model,
            source,
            effort,
            seats,
            pod,
            team,
        } = change;
        let roster = match self.project_roster_internal(project, 500).await {
            Ok(roster) if !roster.has_more => roster,
            Ok(_) => {
                return tool_error(
                    "team_too_large",
                    "This project has more than 500 seats. Nothing was changed.",
                );
            }
            Err(error) => return unavailable(error),
        };
        let targets = match (seats, pod, team) {
            (Some(names), None, false) if !names.is_empty() => {
                let mut targets = Vec::new();
                for name in names {
                    let mut matching = roster.seats.iter().filter(|seat| {
                        seat.id.to_string() == name || seat.name.eq_ignore_ascii_case(&name)
                    });
                    let (Some(seat), None) = (matching.next(), matching.next()) else {
                        return tool_error(
                            "unknown_seat",
                            format!("No unique seat matches `{name}`. Nothing was changed."),
                        );
                    };
                    if !targets.contains(&seat) {
                        targets.push(seat);
                    }
                }
                targets
            }
            (None, Some(name), false) => {
                let Some(pod) = super::pod_from_roster(roster.pods.clone(), &name) else {
                    return tool_error("pod_not_found", "No such pod. Nothing was changed.");
                };
                roster
                    .seats
                    .iter()
                    .filter(|seat| seat.pod == Some(pod.id))
                    .collect()
            }
            (None, None, true) => roster.seats.iter().collect(),
            _ => {
                return tool_error(
                    "invalid_scope",
                    "Give exactly one of `seats`, `pod` or `team: true`. Nothing was changed.",
                );
            }
        };
        let registry = match self.route_registry_snapshot() {
            Ok(registry) => registry,
            Err(error) => return unavailable(error),
        };
        let choices = match self.seat_model_choices(&registry, None).await {
            Ok(choices) => choices,
            Err(error) => return unavailable(error),
        };
        let choice = match choose_model(&choices, &model, source.as_deref(), effort.as_deref()) {
            Ok(choice) => choice,
            Err(ToolOutcome::Error { code, message }) => {
                return tool_error(&code, format!("{message}. Nothing was changed."));
            }
            Err(outcome) => return outcome,
        };
        let (mut changed, mut already_set, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
        for seat in targets {
            let row =
                |effort: Option<String>| serde_json::json!({"seat": seat.name, "effort": effort});
            let skip = |error: RuntimeError| serde_json::json!({"seat": seat.name, "reason": error.to_string()});
            let saved = match self.load_seat_model(Some(project), seat.id).await {
                Ok(selection) => selection.current,
                Err(error) => {
                    skipped.push(skip(error));
                    continue;
                }
            };
            if let Some(route) = saved.filter(|route| {
                route.account == choice.source()
                    && route.model == model
                    && (effort.is_none() || route.effort == effort)
            }) {
                let sent = seat_model_and_effort(self, &registry, Some(&route)).await;
                already_set.push(row(sent.1));
                continue;
            }
            if cancellation.is_cancelled() {
                skipped
                    .push(serde_json::json!({"seat": seat.name, "reason": "the turn was stopped"}));
                continue;
            }
            // Effort and speed left out carry over, as when the user picks a model.
            let target = SeatModelRoute {
                account: choice.source().to_owned(),
                model: model.clone(),
                effort: effort.clone(),
                speed: None,
            };
            match self
                .request_seat_model_change(Some(project), seat.id, target)
                .await
            {
                Ok(selection) => {
                    let sent =
                        seat_model_and_effort(self, &registry, selection.current.as_ref()).await;
                    changed.push(row(sent.1));
                }
                Err(error) => skipped.push(skip(error)),
            }
        }
        crate::tools::tool_success(
            serde_json::json!({
                "model": model,
                "source": choice.source(),
                "counts": {"changed": changed.len(), "already_set": already_set.len(), "skipped": skipped.len()},
                "changed": changed,
                "already_set": already_set,
                "skipped": skipped,
                "applies": "From each seat's next turn. Work in progress is not interrupted.",
            })
            .to_string(),
        )
    }

    /// The account and model a new seat starts on. The creator must name a model when there is a choice, so a
    /// seat never silently copies its creator's; an omitted effort follows the saved preference.
    pub(super) async fn new_seat_route(
        &self,
        creator: (Option<ProjectId>, SeatId),
        model: Option<String>,
        source: Option<String>,
        effort: Option<String>,
    ) -> Result<Option<SeatModelRoute>, ToolOutcome> {
        let unavailable =
            |error: RuntimeError| tool_error("seat_model_unavailable", error.to_string());
        let creator_route = self
            .load_seat_model(creator.0, creator.1)
            .await
            .map_err(unavailable)?
            .current;
        let registry = self.route_registry_snapshot().map_err(unavailable)?;
        let settings = registry.host_settings.clone().unwrap_or_default();
        let creator_summary = creator_route.as_ref().and_then(|current| {
            settings
                .route_summaries
                .iter()
                .find(|route| route.id.as_str() == current.account)
        });
        let choices = self
            .seat_model_choices(&registry, creator_route.as_ref())
            .await
            .map_err(unavailable)?;
        let names = || {
            choices
                .iter()
                .map(|choice| choice.model.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        if model.is_none()
            && choices
                .iter()
                .any(|choice| choice.model != choices[0].model)
        {
            return Err(tool_error(
                "seat_model_required",
                format!(
                    "Choose a model that suits this seat's role. project.list_seats with include_models: true compares them. Available: {}",
                    names()
                ),
            ));
        }
        if model.is_none() && source.is_none() && effort.is_none() && creator_summary.is_none() {
            // Only the user chooses a faster tier.
            return Ok(creator_route.map(|route| SeatModelRoute {
                speed: None,
                ..route
            }));
        }
        let creator_model = creator_route
            .as_ref()
            .map(|route| route.model.clone())
            .filter(|model| !model.is_empty());
        let source = match (source.as_deref(), model.as_ref()) {
            (None, None) => creator_summary.map(|route| route.id.as_str()),
            (source, _) => source,
        };
        let Some(model) = model.or_else(|| {
            creator_summary.map(|route| creator_model.unwrap_or_else(|| route.model.clone()))
        }) else {
            return Err(tool_error(
                "seat_model_required",
                format!("choose a model for the new seat from: {}", names()),
            ));
        };
        let choice = choose_model(&choices, &model, source, effort.as_deref())?;
        let effort = effort.or_else(|| {
            let preference = (self.inner.data_dir.as_deref())
                .map(|dir| self.seat_preference(dir))
                .unwrap_or_default();
            choice.default_effort(preference)
        });
        Ok(Some(SeatModelRoute {
            account: choice.source().to_owned(),
            model,
            effort: Some(effort.unwrap_or_default()),
            speed: None,
        }))
    }
}

/// The named model from the named source, or its only one, offering `effort` when one is asked.
fn choose_model<'a>(
    choices: &'a [ModelChoice],
    model: &str,
    source: Option<&str>,
    effort: Option<&str>,
) -> Result<&'a ModelChoice, ToolOutcome> {
    let mut matching = choices.iter().filter(|choice| choice.model == model);
    let choice = if let Some(source) = source {
        matching
            .find(|choice| choice.source_route.as_str() == source)
            .ok_or_else(|| {
                tool_error(
                    "unknown_seat_model",
                    format!("model {model:?} is not available from source {source:?}"),
                )
            })?
    } else {
        let Some(first) = matching.next() else {
            let names = choices
                .iter()
                .map(|choice| choice.model.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(tool_error(
                "unknown_seat_model",
                format!("model {model:?} is not available; choose one of: {names}"),
            ));
        };
        if matching.next().is_some() {
            return Err(tool_error(
                "ambiguous_seat_model",
                format!(
                    "model {model:?} has several sources; choose a source from project.list_seats"
                ),
            ));
        }
        first
    };
    if let Some(effort) = effort
        && !choice.efforts.iter().any(|level| level == effort)
    {
        return Err(tool_error(
            "invalid_seat_effort",
            if choice.efforts.is_empty() {
                format!("model {model:?} lists no effort levels; omit effort")
            } else {
                format!(
                    "model {model:?} supports these efforts: {}",
                    choice.efforts.join(", ")
                )
            },
        ));
    }
    Ok(choice)
}

fn signed_in_and_resolvable(
    registry: &crate::RouteRegistry,
    account: &crate::ConfiguredRouteSummary,
) -> bool {
    account.can_run()
        && SeatModelRoute::new(account.id.as_str()).is_ok_and(|target| {
            crate::seat_model::resolve_target_route(registry, Some(&target)).is_ok()
        })
}
