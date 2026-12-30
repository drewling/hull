use super::RuntimeHostData;
use hull_runtime::HostProviderRouteSettings;

fn connect_reason(provider_name: &str) -> String {
    format!("Connect {provider_name} to start work.")
}

impl RuntimeHostData {
    pub(crate) fn current_route_settings(&self) -> Result<HostProviderRouteSettings, String> {
        if self.project_contexts.data_dir().is_none() {
            return Ok(self.route_settings.clone());
        }
        let active = self
            .runtime
            .active_host_provider_route_settings()
            .map_err(|_| "Provider settings could not be refreshed. Try again.".to_owned())?;
        Ok(active.unwrap_or_else(|| self.route_settings.clone()))
    }

    /// What each signed-in subscription has left. Quitting cancels a request still in the air.
    pub(crate) async fn plan_usage(&self) -> Vec<hull_runtime::SubscriptionUsage> {
        let cancellation = tokio_util::sync::CancellationToken::new();
        let Some(guard) = self
            .tracker
            .begin_cancellable_operation(cancellation.clone())
        else {
            return Vec::new();
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.plan_usage(cancellation).await
            })
            .await
            .unwrap_or_default()
    }

    /// Refuses new work when nothing is signed in, before any seat or task is created.
    pub(super) fn check_start_route(&self) -> Result<(), String> {
        let settings = self.current_route_settings()?;
        if settings.first_usable_route().is_some() {
            return Ok(());
        }
        Err(settings.route_summaries.first().map_or_else(
            || "No model is set up. Add a provider in Settings.".to_owned(),
            |route| connect_reason(route.provider_name),
        ))
    }

    /// Refuses a route that is not signed in, naming what to connect.
    pub(super) fn check_route(
        settings: &HostProviderRouteSettings,
        route: &hull_runtime::RouteId,
    ) -> Result<(), String> {
        let summary = settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .ok_or_else(|| {
                "The selected model is unavailable. Check provider settings.".to_owned()
            })?;
        if !summary.can_run() {
            return Err(connect_reason(summary.provider_name));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_runtime::{ConfiguredRouteSummary, RouteId};

    #[test]
    fn route_admission_allows_only_explicit_keyless_or_configured_credentials() {
        let route = RouteId::from("route");
        let mut settings = HostProviderRouteSettings {
            route_summaries: vec![ConfiguredRouteSummary {
                id: route.clone(),
                provider_id: "test".into(),
                model: "model".into(),
                hidden_models: Vec::new(),
                provider_name: "Provider",
                oauth_provider: None,
                supports_effort: false,
                allows_keyless: false,
                has_credential_metadata: false,
            }],
            ..HostProviderRouteSettings::default()
        };
        assert!(RuntimeHostData::check_route(&settings, &route).is_err());
        settings.route_summaries[0].oauth_provider = Some(hull_runtime::auth::AuthProvider::OpenAi);
        assert!(RuntimeHostData::check_route(&settings, &route).is_err());
        settings.route_summaries[0].has_credential_metadata = true;
        assert!(RuntimeHostData::check_route(&settings, &route).is_ok());
        settings.route_summaries[0].oauth_provider = None;
        settings.route_summaries[0].has_credential_metadata = false;
        settings.route_summaries[0].allows_keyless = true;
        assert!(RuntimeHostData::check_route(&settings, &route).is_ok());
    }
}
