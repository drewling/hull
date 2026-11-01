use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AddressClass {
    Global,
    Local,
    Invalid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct TargetScope {
    class: AddressClass,
    origin: Option<NormalizedOrigin>,
    addresses: Vec<IpAddr>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct NormalizedOrigin {
    scheme: String,
    host: String,
    port: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TargetError {
    EmptyResolution,
    MixedAddresses,
    InvalidAddress,
    ScopeChanged,
}

impl TargetScope {
    pub(super) fn initial(url: &Url, addresses: &[SocketAddr]) -> Result<Self, TargetError> {
        let class = classify_set(addresses)?;
        let origin = (class == AddressClass::Local).then(|| NormalizedOrigin::from_url(url));
        Ok(Self {
            class,
            origin,
            addresses: normalized_addresses(addresses),
        })
    }

    pub(super) fn validate_hop(
        &self,
        url: &Url,
        addresses: &[SocketAddr],
    ) -> Result<(), TargetError> {
        let class = classify_set(addresses)?;
        if class != self.class {
            return Err(TargetError::ScopeChanged);
        }
        if let Some(origin) = &self.origin
            && (NormalizedOrigin::from_url(url) != *origin
                || normalized_addresses(addresses) != self.addresses)
        {
            return Err(TargetError::ScopeChanged);
        }
        Ok(())
    }
}

impl NormalizedOrigin {
    fn from_url(url: &Url) -> Self {
        let host = match url.host() {
            Some(url::Host::Domain(domain)) => domain.to_ascii_lowercase(),
            Some(url::Host::Ipv4(address)) => address.to_string(),
            Some(url::Host::Ipv6(address)) => address.to_string(),
            None => String::new(),
        };
        Self {
            scheme: url.scheme().to_owned(),
            host,
            port: url.port_or_known_default().unwrap_or(0),
        }
    }
}

fn classify_set(addresses: &[SocketAddr]) -> Result<AddressClass, TargetError> {
    if addresses.is_empty() {
        return Err(TargetError::EmptyResolution);
    }
    let mut class = None;
    for address in addresses {
        let next = classify_address(address.ip());
        if next == AddressClass::Invalid {
            return Err(TargetError::InvalidAddress);
        }
        if class.is_some_and(|current| current != next) {
            return Err(TargetError::MixedAddresses);
        }
        class = Some(next);
    }
    class.ok_or(TargetError::EmptyResolution)
}

fn classify_address(address: IpAddr) -> AddressClass {
    match address {
        IpAddr::V4(address) => classify_v4(address),
        IpAddr::V6(address) => match address.to_ipv4_mapped() {
            Some(mapped) => classify_v4(mapped),
            None => classify_v6(address),
        },
    }
}

fn classify_v4(address: Ipv4Addr) -> AddressClass {
    if address.is_unspecified() || address.is_multicast() || address.is_broadcast() {
        return AddressClass::Invalid;
    }
    let value = u32::from(address);
    let local = [
        (0x0a00_0000, 8),
        (0x6440_0000, 10),
        (0x7f00_0000, 8),
        (0xa9fe_0000, 16),
        (0xac10_0000, 12),
        (0xc0a8_0000, 16),
    ];
    if local
        .iter()
        .any(|(network, prefix)| ipv4_in_prefix(value, *network, *prefix))
    {
        return AddressClass::Local;
    }
    let invalid = [
        (0x0000_0000, 8),
        (0xc000_0000, 24),
        (0xc000_0200, 24),
        (0xc058_6300, 24),
        (0xc612_0000, 15),
        (0xc633_6400, 24),
        (0xcb00_7100, 24),
        (0xf000_0000, 4),
    ];
    if invalid
        .iter()
        .any(|(network, prefix)| ipv4_in_prefix(value, *network, *prefix))
    {
        AddressClass::Invalid
    } else {
        AddressClass::Global
    }
}

fn ipv4_in_prefix(address: u32, network: u32, prefix: u32) -> bool {
    let mask = u32::MAX << (32 - prefix);
    address & mask == network & mask
}

fn classify_v6(address: Ipv6Addr) -> AddressClass {
    if address.is_unspecified() || address.is_multicast() {
        return AddressClass::Invalid;
    }
    if address.is_loopback()
        || ipv6_in_prefix(
            u128::from(address),
            0xfc00_0000_0000_0000_0000_0000_0000_0000,
            7,
        )
        || ipv6_in_prefix(
            u128::from(address),
            0xfe80_0000_0000_0000_0000_0000_0000_0000,
            10,
        )
    {
        return AddressClass::Local;
    }
    let value = u128::from(address);
    let is_global_unicast = ipv6_in_prefix(value, 0x2000_0000_0000_0000_0000_0000_0000_0000, 3);
    let non_global_special = [
        (0x2001_0000_0000_0000_0000_0000_0000_0000, 23),
        (0x2001_0db8_0000_0000_0000_0000_0000_0000, 32),
        (0x2002_0000_0000_0000_0000_0000_0000_0000, 16),
        (0x3fff_0000_0000_0000_0000_0000_0000_0000, 20),
        (0x5f00_0000_0000_0000_0000_0000_0000_0000, 16),
        (0x0064_ff9b_0000_0000_0000_0000_0000_0000, 96),
        (0x0064_ff9b_0001_0000_0000_0000_0000_0000, 48),
    ];
    if is_global_unicast
        && !non_global_special
            .iter()
            .any(|(network, prefix)| ipv6_in_prefix(value, *network, *prefix))
    {
        AddressClass::Global
    } else {
        AddressClass::Invalid
    }
}

fn ipv6_in_prefix(address: u128, network: u128, prefix: u32) -> bool {
    let mask = u128::MAX << (128 - prefix);
    address & mask == network & mask
}

fn normalized_addresses(addresses: &[SocketAddr]) -> Vec<IpAddr> {
    let mut normalized: Vec<_> = addresses
        .iter()
        .map(|address| match address.ip() {
            IpAddr::V6(address) => address
                .to_ipv4_mapped()
                .map_or(IpAddr::V6(address), IpAddr::V4),
            address @ IpAddr::V4(_) => address,
        })
        .collect();
    normalized.sort_unstable();
    normalized.dedup();
    normalized
}

#[cfg(test)]
mod tests {
    
    
    








}
