use tokio::net::TcpListener;
use zdesk_core::{
    identity::{Identity, decode_certificate},
    signaling::{self, SignalingServer, Trust},
};

#[tokio::test]
async fn mutual_tls_enforces_both_device_pins() {
    let host = Identity::generate().unwrap();
    let trusted = Identity::generate().unwrap();
    let untrusted = Identity::generate().unwrap();
    let pinned = decode_certificate(&host.public()).unwrap();
    let server = SignalingServer::new(
        &host,
        vec![Trust {
            certificate: decode_certificate(&trusted.public()).unwrap(),
            control: false,
        }],
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let accept = tokio::spawn(async move {
        let auth = server.accept(listener.accept().await.unwrap().0).await;
        assert!(!auth.unwrap().1);
        let auth = server.accept(listener.accept().await.unwrap().0).await;
        assert!(auth.is_err());
        let auth = server.accept(listener.accept().await.unwrap().0).await;
        assert!(auth.is_err());
    });
    assert!(
        signaling::connect(address, &trusted, pinned.clone())
            .await
            .is_ok()
    );
    let wrong_pin = decode_certificate(&untrusted.public()).unwrap();
    assert!(
        signaling::connect(address, &trusted, wrong_pin)
            .await
            .is_err()
    );
    let _ = signaling::connect(address, &untrusted, pinned).await;
    accept.await.unwrap();
}
