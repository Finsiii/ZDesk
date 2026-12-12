use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use zdesk_core::{identity::Identity, lan_link::LanLink};

#[test]
fn lan_link_round_trips_address_and_public_identity() {
    let identity = Identity::generate().unwrap();
    let address = "[fd00::1]:47950".parse().unwrap();
    let link = LanLink::new(address, identity.public()).unwrap();
    let opening = LanLink::parse(&link.encode().unwrap()).unwrap();
    assert_eq!(opening.address(), address);
    assert_eq!(opening.certificate(), identity.public());
}

#[test]
fn lan_link_rejects_public_addresses_and_incomplete_or_oversized_input() {
    let pin = Identity::generate().unwrap().public();
    for address in ["8.8.8.8:47950", "192.168.1.5:0", "0.0.0.0:47950"] {
        assert!(LanLink::new(address.parse().unwrap(), pin.clone()).is_err());
    }
    for suffix in ["!", "e30", &"A".repeat(16 * 1024)] {
        assert!(LanLink::parse(&format!("zdesk://lan/v1/{suffix}")).is_err());
    }
    let wrong_pin = serde_json::json!({"address": "192.168.1.5:47950", "certificate": "!"});
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&wrong_pin).unwrap());
    assert!(LanLink::parse(&format!("zdesk://lan/v1/{encoded}")).is_err());
}
