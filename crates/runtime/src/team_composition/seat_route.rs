//! Picks the model route a new seat starts on, as a user would in the seat model picker.

use crate::tools::tool_error;
use crate::{ProjectId, Runtime, RuntimeError, SeatId, ToolOutcome};
use hull_core::SeatModelRoute;
use hull_providers::RouteId;

/// Efforts the seat model picker offers.
pub(crate) const SEAT_EFFORTS: [&str; 3] = ["low", "medium", "high"];

struct ModelChoice {
    model: String,
    source_route: RouteId,
    supports_effort: bool,
}

impl Runtime {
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
            let mut models = vec![route.model.clone()];
            if route.credential_route.is_none()
                && let Some(cached) = self.cached_route_models(route.id.clone()).await?
                && let crate::RouteModelDiscovery::Complete { models: listed } = cached.outcome
            {
                models.extend(listed.into_iter().map(|model| model.id));
            }
            for model in models {
                if !choices
                    .iter()
                    .any(|choice| choice.model == model && choice.source_route == source_route)
                {
                    choices.push(ModelChoice {
                        model,
                        source_route: source_route.clone(),
                        supports_effort: route.supports_effort,
                    });
                }
            }
        }
        Ok(choices)
    }

    /// Model names a seat can be created with, for agents choosing one.
    pub(crate) async fn seat_model_options(&self) -> Result<Vec<(String, String)>, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        Ok(self
            .seat_model_choices(&registry)
            .await?
            .into_iter()
            .map(|choice| (choice.model, choice.source_route.as_str().to_owned()))
            .collect())
    }

    /// The route a new seat starts on. Omitted `model` and `effort` default to the creating
    /// seat's own, so a new seat never silently lands on the host default route.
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
        if model.is_none() && source.is_none() && effort.is_none() {
            return Ok(creator_route);
        }
        if let Some(effort) = effort.as_deref()
            && !SEAT_EFFORTS.contains(&effort)
        {
            return Err(tool_error(
                "invalid_seat_effort",
                format!("effort must be one of: {}", SEAT_EFFORTS.join(", ")),
            ));
        }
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
        if effort.is_some() && !choice.supports_effort {
            return Err(tool_error(
                "invalid_seat_effort",
                format!("model {model:?} does not take an effort; omit effort"),
            ));
        }
        let effort = effort.or_else(|| {
            creator_summary
                .filter(|_| choice.supports_effort)
                .and_then(|route| route_effort(&route.id))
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
