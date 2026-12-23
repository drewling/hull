//! Picks the model route a new seat starts on, as a user would in the seat model picker.

use crate::tools::tool_error;
use crate::{ProjectId, Runtime, RuntimeError, SeatId, ToolOutcome};
use hull_core::SeatModelRoute;
use hull_providers::RouteId;
use std::collections::HashMap;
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

pub(crate) struct ModelChoice {
    pub(crate) model: String,
    pub(crate) display_name: Option<String>,
    source_route: RouteId,
    /// Effort levels the provider catalog lists for this model; none means no override is offered.
    pub(crate) efforts: Vec<String>,
    /// A signed-in route already runs this model; otherwise it is only listed by the catalog.
    pub(crate) configured: bool,
    /// The configured route's saved effort takes precedence over the new-seat preference.
    saved_effort: Option<String>,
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
        self.saved_effort
            .clone()
            .or_else(|| preference.effort(&self.efforts))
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

    /// Models a seat can use: each signed-in configured route's model and the last recorded
    /// catalog of each base route, first route first.
    async fn seat_model_choices(
        &self,
        registry: &crate::RouteRegistry,
    ) -> Result<Vec<ModelChoice>, RuntimeError> {
        let Some(settings) = registry.host_settings.as_ref() else {
            return Ok(Vec::new());
        };
        let mut choices: Vec<ModelChoice> = Vec::new();
        let mut catalogs = HashMap::new();
        for route in &settings.route_summaries {
            if !signed_in_and_resolvable(registry, route) {
                continue;
            }
            let source_route = route.credential_route.clone().unwrap_or(route.id.clone());
            if !catalogs.contains_key(&source_route) {
                catalogs.insert(
                    source_route.clone(),
                    self.recorded_models(&source_route).await?,
                );
            }
            let recorded = &catalogs[&source_route];
            let mut models: Vec<(&hull_providers::ProviderModel, bool)> =
                if route.credential_route.is_none() {
                    recorded
                        .iter()
                        .filter(|model| model.id != route.model)
                        .map(|model| (model, false))
                        .collect()
                } else {
                    Vec::new()
                };
            if let Some(own) = recorded.iter().find(|model| model.id == route.model) {
                models.insert(0, (own, true));
            }
            let own_listed = models.first().is_some_and(|(_, configured)| *configured);
            let unlisted;
            if !own_listed {
                unlisted = hull_providers::ProviderModel {
                    speeds: Vec::new(),
                    accepts_images: None,
                    id: route.model.clone(),
                    display_name: None,
                    context_window_tokens: None,
                    max_output_tokens: None,
                    pricing: None,
                    supported_efforts: Vec::new(),
                };
                models.insert(0, (&unlisted, true));
            }
            for (model, configured) in models {
                if let Some(existing) = choices
                    .iter_mut()
                    .find(|choice| choice.model == model.id && choice.source_route == source_route)
                {
                    existing.configured |= configured;
                    if existing.display_name.is_none() {
                        existing.display_name.clone_from(&model.display_name);
                    }
                    if existing.context_window_tokens.is_none() {
                        existing.context_window_tokens = model.context_window_tokens;
                    }
                    if existing.max_output_tokens.is_none() {
                        existing.max_output_tokens = model.max_output_tokens;
                    }
                    if existing.accepts_images.is_none() {
                        existing.accepts_images = model.accepts_images;
                    }
                    if configured {
                        existing.saved_effort =
                            saved_effort_for(settings, registry, &source_route, &model.id);
                    }
                } else {
                    choices.push(ModelChoice {
                        model: model.id.clone(),
                        display_name: model.display_name.clone(),
                        source_route: source_route.clone(),
                        efforts: if route.supports_effort {
                            model.supported_efforts.clone()
                        } else {
                            Vec::new()
                        },
                        configured,
                        saved_effort: configured
                            .then(|| saved_effort_for(settings, registry, &source_route, &model.id))
                            .flatten(),
                        context_window_tokens: model.context_window_tokens,
                        max_output_tokens: model.max_output_tokens,
                        accepts_images: model.accepts_images,
                    });
                }
            }
        }
        // Models a signed-in route already runs lead; the sort keeps route order within each group.
        choices.sort_by_key(|choice| !choice.configured);
        Ok(choices)
    }

    /// Models a seat can be created with, with source and effort levels, for agents choosing one.
    pub(crate) async fn seat_model_options(&self) -> Result<Vec<ModelChoice>, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        self.seat_model_choices(&registry).await
    }

    /// Refreshes one eligible base route's provider catalog for an explicit staffing request.
    pub(crate) async fn refresh_seat_model_source(
        &self,
        source: RouteId,
        cancellation: CancellationToken,
    ) -> Result<crate::RouteModels, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let eligible = registry.host_settings.as_ref().is_some_and(|settings| {
            settings.route_summaries.iter().any(|route| {
                route.id == source
                    && route.credential_route.is_none()
                    && signed_in_and_resolvable(&registry, route)
            })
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

    /// The route a new seat starts on. The creator must name a model when there is a choice, so a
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
        let route_effort = |route: &RouteId| {
            settings
                .request_defaults
                .iter()
                .find(|(id, _)| id == route)
                .and_then(|(_, defaults)| defaults.effort.clone())
        };
        let creator_summary = creator_route.as_ref().and_then(|current| {
            settings
                .route_summaries
                .iter()
                .find(|route| route.id.as_str() == current.route_id)
        });
        let choices = self
            .seat_model_choices(&registry)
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
            return Ok(creator_route);
        }
        let source = match (source.as_deref(), model.as_ref()) {
            (None, None) => creator_summary.map(|route| {
                route
                    .credential_route
                    .as_ref()
                    .unwrap_or(&route.id)
                    .as_str()
            }),
            (source, _) => source,
        };
        let Some(model) = model.or_else(|| creator_summary.map(|route| route.model.clone())) else {
            return Err(tool_error(
                "seat_model_required",
                format!("choose a model for the new seat from: {}", names()),
            ));
        };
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
                return Err(tool_error(
                    "unknown_seat_model",
                    format!(
                        "model {model:?} is not available; choose one of: {}",
                        names()
                    ),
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
        if let Some(effort) = effort.as_deref()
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
        let effort = effort.or_else(|| {
            let preference = (self.inner.data_dir.as_deref())
                .map(|dir| self.seat_preference(dir))
                .unwrap_or_default();
            choice.default_effort(preference)
        });
        let usable = |route: &&crate::ConfiguredRouteSummary| {
            signed_in_and_resolvable(&registry, route)
                && route.model == model
                && route.credential_route.as_ref().unwrap_or(&route.id) == &choice.source_route
                && effort
                    .as_ref()
                    .is_none_or(|effort| route_effort(&route.id).as_ref() == Some(effort))
        };
        let existing = creator_summary
            .filter(usable)
            .or_else(|| settings.route_summaries.iter().find(usable))
            .map(|route| route.id.clone());
        let route = match existing {
            Some(route) => route,
            None => {
                let data_dir = self
                    .inner
                    .data_dir
                    .clone()
                    .ok_or_else(|| unavailable(RuntimeError::SeatModelRouteUnavailable))?;
                self.ensure_catalog_route_admitted(
                    &data_dir,
                    choice.source_route.clone(),
                    model,
                    effort,
                )
                .await
                .map_err(unavailable)?
            }
        };
        Ok(Some(SeatModelRoute {
            route_id: route.as_str().to_owned(),
            speed: None,
        }))
    }
}

/// Prefer the user's default route; otherwise inherit only an effort every configured alias
/// agrees on.
fn saved_effort_for(
    settings: &crate::HostProviderRouteSettings,
    registry: &crate::RouteRegistry,
    source: &RouteId,
    model: &str,
) -> Option<String> {
    let matching = || {
        settings.route_summaries.iter().filter(|route| {
            signed_in_and_resolvable(registry, route)
                && route.model == model
                && route.credential_route.as_ref().unwrap_or(&route.id) == source
        })
    };
    let effort = |route: &crate::ConfiguredRouteSummary| {
        settings
            .request_defaults
            .iter()
            .find(|(id, _)| id == &route.id)
            .and_then(|(_, defaults)| defaults.effort.clone())
    };
    saved_effort_from(
        settings.default_route.as_ref(),
        matching().map(|route| (route.id.clone(), effort(route))),
    )
}

fn saved_effort_from(
    default: Option<&RouteId>,
    aliases: impl IntoIterator<Item = (RouteId, Option<String>)>,
) -> Option<String> {
    let aliases = aliases.into_iter().collect::<Vec<_>>();
    if let Some(default) = default
        && let Some((_, effort)) = aliases.iter().find(|(route, _)| route == default)
    {
        return effort.clone();
    }
    let mut efforts = aliases.into_iter().map(|(_, effort)| effort);
    let first = efforts.next()?;
    efforts
        .all(|candidate| candidate == first)
        .then_some(first)
        .flatten()
}

fn signed_in_and_resolvable(
    registry: &crate::RouteRegistry,
    route: &crate::ConfiguredRouteSummary,
) -> bool {
    let target = SeatModelRoute {
        route_id: route.id.as_str().to_owned(),
        speed: None,
    };
    (route.oauth_provider.is_none() || route.has_credential_metadata)
        && crate::seat_model::resolve_target_route(registry, Some(&target)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_model_keeps_its_saved_effort() {
        let choice = ModelChoice {
            model: "model".into(),
            display_name: None,
            source_route: RouteId::from("route"),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            configured: true,
            saved_effort: Some("high".into()),
            context_window_tokens: None,
            max_output_tokens: None,
            accepts_images: None,
        };
        assert_eq!(
            choice.default_effort(SeatPreference::Balanced).as_deref(),
            Some("high")
        );
    }

    #[test]
    fn explicit_effort_can_override_the_configured_default() {
        let choice = ModelChoice {
            model: "model".into(),
            display_name: None,
            source_route: RouteId::from("route"),
            efforts: vec!["low".into(), "high".into()],
            configured: true,
            saved_effort: Some("high".into()),
            context_window_tokens: None,
            max_output_tokens: None,
            accepts_images: None,
        };
        assert_eq!(
            choice.default_effort(SeatPreference::Speed).as_deref(),
            Some("high")
        );
        assert!(choice.efforts.iter().any(|effort| effort == "low"));
    }

    #[test]
    fn default_route_effort_wins_over_conflicting_aliases() {
        let effort = saved_effort_from(
            Some(&RouteId::from("default")),
            [
                (RouteId::from("earlier"), Some("low".into())),
                (RouteId::from("default"), Some("high".into())),
            ],
        );
        assert_eq!(effort.as_deref(), Some("high"));
    }

    #[test]
    fn conflicting_alias_efforts_fall_back_to_the_preference() {
        let effort = saved_effort_from(
            None,
            [
                (RouteId::from("one"), Some("low".into())),
                (RouteId::from("two"), Some("high".into())),
            ],
        );
        assert_eq!(effort, None);
    }
}
