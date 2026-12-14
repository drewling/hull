//! Picks the model route a new seat starts on, as a user would in the seat model picker.

use crate::tools::tool_error;
use crate::{ProjectId, Runtime, RuntimeError, SeatId, ToolOutcome};
use hull_core::SeatModelRoute;
use hull_providers::RouteId;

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
    source_route: RouteId,
    /// Effort levels the provider catalog lists for this model; none means no override is offered.
    pub(crate) efforts: Vec<String>,
    /// A signed-in route already runs this model; otherwise it is only listed by the catalog.
    pub(crate) configured: bool,
    pub(crate) context_window_tokens: Option<u32>,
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
        for route in &settings.route_summaries {
            if !signed_in_and_resolvable(registry, route) {
                continue;
            }
            let source_route = route.credential_route.clone().unwrap_or(route.id.clone());
            let recorded = self.recorded_models(&source_route).await?;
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
                } else {
                    choices.push(ModelChoice {
                        model: model.id.clone(),
                        source_route: source_route.clone(),
                        efforts: if route.supports_effort {
                            model.supported_efforts.clone()
                        } else {
                            Vec::new()
                        },
                        configured,
                        context_window_tokens: model.context_window_tokens,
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

    /// The route a new seat starts on. An omitted model follows the creating seat; an omitted
    /// effort follows the saved new-seat preference.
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
        if model.is_none() && source.is_none() && effort.is_none() && creator_summary.is_none() {
            return Ok(creator_route);
        }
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
            preference.effort(&choice.efforts)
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
        }))
    }
}

fn signed_in_and_resolvable(
    registry: &crate::RouteRegistry,
    route: &crate::ConfiguredRouteSummary,
) -> bool {
    let target = SeatModelRoute {
        route_id: route.id.as_str().to_owned(),
    };
    (route.oauth_provider.is_none() || route.has_credential_metadata)
        && crate::seat_model::resolve_target_route(registry, Some(&target)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::SeatPreference;
    use crate::{RouteModelDiscovery, RouteModels, Runtime};
    use hull_core::SeatModelRoute;
    use hull_providers::{ProviderModel, RouteId};

    #[tokio::test]
    async fn seat_models_carry_the_effort_levels_their_catalog_lists() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let runtime = Runtime::open_local(data_dir).await.unwrap();
        let route = RouteId::from("anthropic_subscription_oauth");
        let receipt = crate::auth::begin_auth_receipt(data_dir, route.as_str()).unwrap();
        crate::auth::set_credential_async(
            data_dir,
            crate::auth::AuthProvider::Anthropic,
            route.as_str(),
            &hull_providers::CredentialRef::from("synthetic-reference"),
            &receipt,
        )
        .await
        .unwrap();
        runtime.refresh_host_provider_routes(data_dir).unwrap();
        let model = |id: &str, efforts: &[&str]| ProviderModel {
            id: id.to_owned(),
            display_name: None,
            context_window_tokens: None,
            max_output_tokens: None,
            pricing: None,
            supported_efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
        };
        let listed = RouteModels {
            outcome: RouteModelDiscovery::Complete {
                models: vec![
                    model(
                        hull_providers::DEFAULT_ANTHROPIC_MODEL,
                        &["low", "xhigh", "max"],
                    ),
                    model("no-levels", &[]),
                ],
            },
            cached: false,
            authentication_required: false,
            refused: false,
        };
        runtime.store_route_models(&route, &listed).await.unwrap();

        let options = runtime.seat_model_options().await.unwrap();

        let efforts = |id: &str| {
            options
                .iter()
                .find(|choice| choice.model == id)
                .map(|choice| choice.efforts.clone())
        };
        // The signed-in route's own model leads; catalog-only models follow it.
        assert_eq!(options[0].model, hull_providers::DEFAULT_ANTHROPIC_MODEL);
        assert!(options[0].configured);
        assert!(
            options
                .iter()
                .any(|choice| choice.model == "no-levels" && !choice.configured)
        );
        assert!(
            options
                .iter()
                .skip_while(|choice| choice.configured)
                .all(|choice| !choice.configured)
        );
        assert_eq!(
            efforts(hull_providers::DEFAULT_ANTHROPIC_MODEL).unwrap(),
            ["low", "xhigh", "max"]
        );
        assert!(efforts("no-levels").unwrap().is_empty());
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn selecting_a_configured_model_clears_an_effort_it_no_longer_supports() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let runtime = Runtime::open_local(data_dir).await.unwrap();
        let route = RouteId::from("anthropic_subscription_oauth");
        let receipt = crate::auth::begin_auth_receipt(data_dir, route.as_str()).unwrap();
        crate::auth::set_credential_async(
            data_dir,
            crate::auth::AuthProvider::Anthropic,
            route.as_str(),
            &hull_providers::CredentialRef::from("synthetic-reference"),
            &receipt,
        )
        .await
        .unwrap();
        runtime.refresh_host_provider_routes(data_dir).unwrap();
        runtime
            .store_route_models(
                &route,
                &RouteModels {
                    outcome: RouteModelDiscovery::Complete {
                        models: vec![ProviderModel {
                            id: hull_providers::DEFAULT_ANTHROPIC_MODEL.into(),
                            display_name: None,
                            context_window_tokens: None,
                            max_output_tokens: None,
                            pricing: None,
                            supported_efforts: vec!["low".into()],
                        }],
                    },
                    cached: false,
                    authentication_required: false,
                    refused: false,
                },
            )
            .await
            .unwrap();
        runtime
            .set_provider_route_effort(data_dir, &route, Some("high".into()))
            .unwrap();

        runtime
            .request_seat_model_change(
                None,
                runtime.hull_seat_id(),
                SeatModelRoute::new(route.as_str()).unwrap(),
            )
            .await
            .unwrap();

        assert!(
            runtime
                .active_host_provider_route_settings()
                .unwrap()
                .unwrap()
                .request_defaults
                .iter()
                .find(|(configured, _)| configured == &route)
                .unwrap()
                .1
                .effort
                .is_none()
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[test]
    fn the_preference_picks_the_level_a_new_seat_starts_on() {
        let levels = ["low", "medium", "high", "xhigh"].map(String::from);
        let pick = |preference: SeatPreference, levels: &[String]| preference.effort(levels);
        assert_eq!(pick(SeatPreference::Speed, &levels).as_deref(), Some("low"));
        assert_eq!(
            pick(SeatPreference::Balanced, &levels).as_deref(),
            Some("medium")
        );
        assert_eq!(
            pick(SeatPreference::DeeperReasoning, &levels).as_deref(),
            Some("xhigh")
        );
        let two = ["low", "high"].map(String::from);
        assert_eq!(pick(SeatPreference::Balanced, &two).as_deref(), Some("low"));
        assert_eq!(pick(SeatPreference::Balanced, &[]), None);
        assert_eq!(SeatPreference::from_name(None), SeatPreference::Balanced);
        assert_eq!(
            SeatPreference::from_name(Some("deeper_reasoning")),
            SeatPreference::DeeperReasoning
        );
    }
}
