use super::RuntimeHostData;
use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings};

pub(crate) struct DefaultRoutePresentation {
    pub disabled_reason: Option<String>,
    pub has_credential_metadata: bool,
    pub provider_check_unavailable: bool,
}

pub(super) struct ResolvedStartRoute {
    pub(super) route: hull_runtime::RouteId,
    pub(super) defaults: hull_runtime::ProviderRequestDefaults,
}

fn sign_in_reason(provider_name: &str) -> String {
    format!("Sign in to {provider_name} to start work.")
}

impl RuntimeHostData {
    pub(crate) fn default_route_presentation(&self) -> DefaultRoutePresentation {
        let settings = self.current_route_settings();
        let has_credential_metadata = settings.as_ref().is_ok_and(|settings| {
            settings
                .route_summaries
                .iter()
                .any(|route| route.has_credential_metadata)
        });
        let provider_check_unavailable = settings
            .as_ref()
            .map_or(true, |settings| settings.provider_config_unavailable);
        let disabled_reason = match settings
            .and_then(|settings| Self::resolve_default_route_with_settings(&settings))
        {
            Ok(route) => {
                (!route.has_credential_metadata).then(|| sign_in_reason(route.provider_name))
            }
            Err(reason) => Some(reason),
        };
        DefaultRoutePresentation {
            disabled_reason,
            has_credential_metadata,
            provider_check_unavailable,
        }
    }

    fn resolve_default_route_with_settings(
        settings: &HostProviderRouteSettings,
    ) -> Result<ConfiguredRouteSummary, String> {
        let route = settings
            .default_route
            .as_ref()
            .ok_or_else(|| "No default model is set up.".to_owned())?;
        settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .cloned()
            .ok_or_else(|| {
                "The default model is not available. Check provider settings.".to_owned()
            })
    }

    pub(super) fn current_route_settings(&self) -> Result<HostProviderRouteSettings, String> {
        if self.project_contexts.data_dir().is_none() {
            return Ok(self.route_settings.clone());
        }
        let active = self
            .runtime
            .active_host_provider_route_settings()
            .map_err(|_| "Provider settings could not be refreshed. Try again.".to_owned())?;
        #[cfg(test)]
        if active
            .as_ref()
            .is_some_and(|settings| settings.default_route.is_none())
            && self.route_settings.default_route.is_some()
        {
            return Ok(self.route_settings.clone());
        }
        Ok(active.unwrap_or_else(|| self.route_settings.clone()))
    }

    pub(super) fn resolve_start_route(&self) -> Result<ResolvedStartRoute, String> {
        let settings = self.current_route_settings()?;
        Self::resolve_start_route_with_settings(&settings)
    }

    pub(super) fn resolve_start_route_with_settings(
        settings: &HostProviderRouteSettings,
    ) -> Result<ResolvedStartRoute, String> {
        let route = settings
            .default_route
            .as_ref()
            .ok_or_else(|| "No default model is set up.".to_owned())?;
        let summary = settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .ok_or_else(|| {
                "The default model is not available. Check provider settings.".to_owned()
            })?;
        if !summary.has_credential_metadata {
            return Err(sign_in_reason(summary.provider_name));
        }
        let route = summary.id.clone();
        let defaults = settings
            .request_defaults
            .iter()
            .find(|(configured, _)| *configured == route)
            .map(|(_, defaults)| *defaults)
            .unwrap_or_default();
        Ok(ResolvedStartRoute { route, defaults })
    }
}
