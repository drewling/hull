use super::target::{TargetError, TargetScope};
use std::net::SocketAddr;
use tokio::net::lookup_host;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AddressResolutionError {
    Unavailable,
    Unsafe,
}

pub(crate) async fn resolve_global_host(
    host: &str,
) -> Result<Vec<SocketAddr>, AddressResolutionError> {
    let addresses = lookup_host((host, 443))
        .await
        .map(Iterator::collect::<Vec<_>>)
        .map_err(|_| AddressResolutionError::Unavailable)?;
    TargetScope::initial_global(&addresses).map_err(|error| match error {
        TargetError::EmptyResolution
        | TargetError::MixedAddresses
        | TargetError::InvalidAddress
        | TargetError::ScopeChanged => AddressResolutionError::Unsafe,
    })?;
    Ok(addresses)
}

pub(crate) fn pinned_https_client(
    host: &str,
    addresses: &[SocketAddr],
) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .no_proxy()
        .resolve_to_addrs(host, addresses)
        .build()
}
