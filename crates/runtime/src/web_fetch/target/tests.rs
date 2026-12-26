use super::{AddressClass, TargetError, TargetScope, classify_address};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[test]
fn classifies_special_and_mapped_addresses() {
    use AddressClass::{Global, Invalid, Local};
    for (address, class) in [
        ("93.184.216.34", Global),
        ("127.0.0.1", Local),
        ("169.254.1.1", Local),
        ("::ffff:127.0.0.1", Local),
        ("2001:db8::1", Invalid),
        ("fc00::1", Local),
        ("fe80::1", Local),
        ("2001:4860::1", Global),
        ("2001:20::1", Invalid),
        ("64:ff9b::7f00:1", Invalid),
        ("64:ff9b:1::1", Invalid),
        ("::", Invalid),
        ("ff02::1", Invalid),
    ] {
        assert_eq!(
            classify_address(address.parse().unwrap()),
            class,
            "{address}"
        );
    }
}

#[test]
fn public_scope_rejects_loopback_redirect_before_connecting() {
    let initial = [SocketAddr::new("93.184.216.34".parse().unwrap(), 443)];
    let loopback = [SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 80)];
    let scope = TargetScope::initial(&initial).unwrap();
    assert_eq!(
        scope.validate_hop(&loopback),
        Err(TargetError::ScopeChanged)
    );
    let link_local = [SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(169, 254, 1, 1)),
        80,
    )];
    assert_eq!(
        scope.validate_hop(&link_local),
        Err(TargetError::ScopeChanged)
    );
}

#[test]
fn mixed_addresses_are_ambiguous_but_local_redirects_can_change_address_class() {
    let local = [SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080)];
    let scope = TargetScope::initial(&local).unwrap();
    let another_local_target = [SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        8080,
    )];
    assert_eq!(scope.validate_hop(&another_local_target), Ok(()));
    let public_target = [SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
        443,
    )];
    assert_eq!(scope.validate_hop(&public_target), Ok(()));
    let mixed = [
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 8080),
    ];
    assert_eq!(
        TargetScope::initial(&mixed),
        Err(TargetError::MixedAddresses)
    );
}

#[test]
fn github_host_resolution_requires_only_global_addresses() {
    let public_address = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
    assert!(TargetScope::initial_global(&[public_address]).is_ok());

    let loopback_address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 443);
    assert_eq!(
        TargetScope::initial_global(&[loopback_address]),
        Err(TargetError::InvalidAddress)
    );
    let mixed = [public_address, loopback_address];
    assert_eq!(
        TargetScope::initial_global(&mixed),
        Err(TargetError::MixedAddresses)
    );
}
