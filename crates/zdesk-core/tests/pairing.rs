use std::{path::PathBuf, sync::Arc};

use tokio::io::duplex;
use zdesk_core::{
    identity::{Identity, decode_certificate},
    pairing::{PairingHost, PairingLink, redeem},
    signaling::{SessionGrant, connect_stream},
};

fn host(identity: Arc<Identity>, roster: PathBuf) -> PairingHost {
    PairingHost::new(identity, Vec::new(), Vec::new(), Vec::new(), roster, None).unwrap()
}

async fn pair(host: &PairingHost, link: &PairingLink, client: &Identity) -> bool {
    let (a, b) = duplex(16_384);
    let (server, client) = tokio::join!(host.accept(a), redeem(link, client, b));
    match (server, client) {
        (Ok(None), Ok(())) => true,
        (Err(_), Err(_)) => false,
        _ => panic!("client and host disagree on pairing result"),
    }
}

async fn desktop(
    host: &PairingHost,
    link: &PairingLink,
    client: &Identity,
) -> Option<SessionGrant> {
    let (a, b) = duplex(16_384);
    let (server, client) = tokio::join!(
        host.accept(a),
        connect_stream(b, client, link.certificate.clone())
    );
    if let Ok(Some((_, grant))) = server {
        assert!(client.is_ok());
        Some(grant)
    } else {
        None
    }
}

#[tokio::test]
async fn qr_pairs_once_and_desktop_grant_survives_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roster.json");
    let identity = Arc::new(Identity::generate().unwrap());
    let client = Identity::generate().unwrap();
    let paired_host = host(identity.clone(), path.clone());
    let address = "192.168.1.10:47950".parse().unwrap();
    let invitation = paired_host
        .invite(address, true, Default::default())
        .unwrap();
    let code = invitation.encode().unwrap();
    let link = PairingLink::parse(&code).unwrap();
    assert_eq!(link.address, address);

    assert!(pair(&paired_host, &link, &client).await);
    let stranger = Identity::generate().unwrap();
    assert!(!pair(&paired_host, &link, &stranger).await);
    assert!(desktop(&paired_host, &link, &stranger).await.is_none());

    drop(paired_host);
    let restarted = host(identity, path);
    assert_eq!(
        desktop(&restarted, &link, &client).await,
        Some(SessionGrant::Desktop {
            control: true,
            audio: false
        }),
    );
}

#[tokio::test]
async fn qr_rejects_wrong_host_pin_and_unknown_desktop_client() {
    let directory = tempfile::tempdir().unwrap();
    let identity = Arc::new(Identity::generate().unwrap());
    let host = host(identity.clone(), directory.path().join("roster.json"));
    let client = Identity::generate().unwrap();
    let mut link = host
        .invite(
            "100.112.0.8:47950".parse().unwrap(),
            false,
            Default::default(),
        )
        .unwrap();

    let other_certificate = decode_certificate(&Identity::generate().unwrap().public()).unwrap();
    let pin = std::mem::replace(&mut link.certificate, other_certificate);
    assert!(!pair(&host, &link, &client).await);
    link.certificate = pin;
    assert!(desktop(&host, &link, &client).await.is_none());

    assert!(pair(&host, &link, &client).await);
    assert_eq!(
        desktop(&host, &link, &client).await,
        Some(SessionGrant::Desktop {
            control: false,
            audio: false
        }),
    );
}

#[tokio::test]
async fn concurrent_redemption_grants_exactly_one_device() {
    let directory = tempfile::tempdir().unwrap();
    let host = host(
        Arc::new(Identity::generate().unwrap()),
        directory.path().join("roster.json"),
    );
    let invitation = host
        .invite(
            "192.168.1.10:47950".parse().unwrap(),
            false,
            Default::default(),
        )
        .unwrap();
    let first = Identity::generate().unwrap();
    let second = Identity::generate().unwrap();
    let (one, two) = tokio::join!(
        pair(&host, &invitation, &first),
        pair(&host, &invitation, &second)
    );
    assert_ne!(one, two);
    assert_eq!(desktop(&host, &invitation, &first).await.is_some(), one);
    assert_eq!(desktop(&host, &invitation, &second).await.is_some(), two);
}

#[test]
fn rejects_excessive_qr_and_invalid_addresses() {
    let directory = tempfile::tempdir().unwrap();
    let host = host(
        Arc::new(Identity::generate().unwrap()),
        directory.path().join("roster.json"),
    );
    assert!(PairingLink::parse(&format!("zdesk://pair/v1/{}", "A".repeat(2049))).is_err());
    assert!(
        host.invite("8.8.8.8:47950".parse().unwrap(), false, Default::default())
            .is_err()
    );
    assert!(
        host.invite("192.168.1.10:0".parse().unwrap(), false, Default::default())
            .is_err()
    );
}

#[test]
fn roster_writer_is_exclusive() {
    let directory = tempfile::tempdir().unwrap();
    let roster = directory.path().join("roster.json");
    let identity = Arc::new(Identity::generate().unwrap());
    let first = host(identity.clone(), roster.clone());
    assert!(
        PairingHost::new(
            identity.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            roster.clone(),
            None,
        )
        .is_err()
    );
    drop(first);
    host(identity, roster);
}
