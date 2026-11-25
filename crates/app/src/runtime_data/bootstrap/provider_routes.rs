use super::RuntimeHostData;
use hull_runtime::HostProviderRouteSettings;

pub(super) struct ResolvedStartRoute {
    pub(super) route: hull_runtime::RouteId,
    pub(super) defaults: hull_runtime::ProviderRequestDefaults,
}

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
        Self::resolve_route_with_settings(settings, route)
    }

    pub(super) fn resolve_route_with_settings(
        settings: &HostProviderRouteSettings,
        route: &hull_runtime::RouteId,
    ) -> Result<ResolvedStartRoute, String> {
        let summary = settings
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .ok_or_else(|| {
                "The default model is not available. Check provider settings.".to_owned()
            })?;
        if !summary.has_credential_metadata && !summary.allows_keyless {
            return Err(connect_reason(summary.provider_name));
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

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::ProjectId;
    use hull_runtime::{ConfiguredRouteSummary, RouteId, Runtime, ShutdownMode, Store};

    #[test]
    fn route_admission_allows_only_explicit_keyless_or_configured_credentials() {
        let route = RouteId::from("route");
        let mut settings = HostProviderRouteSettings {
            default_route: Some(route.clone()),
            route_summaries: vec![ConfiguredRouteSummary {
                id: route.clone(),
                enabled: true,
                provider_id: "test".into(),
                credential_route: None,
                model: "model".into(),
                provider_name: "Provider",
                oauth_provider: None,
                allows_keyless: false,
                has_credential_metadata: false,
            }],
            ..HostProviderRouteSettings::default()
        };
        assert!(RuntimeHostData::resolve_route_with_settings(&settings, &route).is_err());
        settings.route_summaries[0].oauth_provider = Some(hull_runtime::auth::AuthProvider::OpenAi);
        assert!(RuntimeHostData::resolve_route_with_settings(&settings, &route).is_err());
        settings.route_summaries[0].has_credential_metadata = true;
        assert!(RuntimeHostData::resolve_route_with_settings(&settings, &route).is_ok());
        settings.route_summaries[0].oauth_provider = None;
        settings.route_summaries[0].has_credential_metadata = false;
        settings.route_summaries[0].allows_keyless = true;
        assert!(RuntimeHostData::resolve_route_with_settings(&settings, &route).is_ok());
    }

    #[test]
    fn active_empty_routes_override_stale_cached_routes() {
        let root = tempfile::tempdir().expect("test data directory");
        let runtime = Runtime::new(
            Store::open(root.path().join("hull.sqlite")).expect("test Store opens"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("Runtime starts");
        runtime
            .set_initial_host_provider_route_settings(HostProviderRouteSettings::default())
            .expect("empty live route settings are installed");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test executor starts");

        let stale_route = RouteId::from("stale-route");
        let cached_settings = HostProviderRouteSettings {
            default_route: Some(stale_route.clone()),
            configured_routes: vec![stale_route.clone()],
            route_summaries: vec![ConfiguredRouteSummary {
                id: stale_route,
                enabled: true,
                provider_id: "stale-provider".into(),
                credential_route: None,
                model: "stale-model".into(),
                provider_name: "OpenAI",
                oauth_provider: None,
                allows_keyless: false,
                has_credential_metadata: true,
            }],
            ..HostProviderRouteSettings::default()
        };
        let mut data = crate::runtime_data::bootstrap::RuntimeProjectData::for_test_with_data_dir(
            runtime.clone(),
            executor.handle().clone(),
            ProjectId::new(),
            "Live provider settings",
            root.path().to_path_buf(),
        );
        data.host.route_settings = cached_settings;

        assert_eq!(
            data.current_route_settings()
                .expect("active route settings load"),
            HostProviderRouteSettings::default()
        );
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after live settings read");
    }
}
