mod missing_oauth_profile;
mod project_context;
mod provider_routes;

pub(crate) use project_context::ProjectContextRegistrationGate;
pub use provider_routes::*;
pub(crate) use provider_routes::{
    ensure_catalog_route, set_default_route, valid_endpoint, write_atomically,
};
