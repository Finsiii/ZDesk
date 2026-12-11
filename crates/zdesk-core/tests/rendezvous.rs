use anyhow::Result;
use tokio::{net::TcpListener, time::timeout};
use zdesk_core::{
    identity::{Identity, decode_certificate},
    protocol,
    rendezvous::{self, Route, Server},
    signaling::{self, SignalingServer, Trust},
};

#[tokio::test]
async fn only_routed_devices_can_open_an_endpoint_authenticated_stream() -> Result<()> {
    let rendezvous_identity = Identity::generate()?;
    let host = Identity::generate()?;
    let client = Identity::generate()?;
    let unrelated = Identity::generate()?;
    let cert = |identity: &Identity| decode_certificate(&identity.public());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let broker = Server::new(
        &rendezvous_identity,
        vec![
            Route {
                host: cert(&host)?,
                clients: vec![cert(&client)?],
            },
            Route {
                host: cert(&unrelated)?,
                clients: vec![cert(&unrelated)?],
            },
        ],
    )?;
    let broker = tokio::spawn(async move { broker.serve(&listener).await });
    let inner = SignalingServer::new(
        &host,
        vec![Trust {
            certificate: cert(&client)?,
            control: true,
        }],
    )?;
    let pin = cert(&rendezvous_identity)?;
    let pending = rendezvous::register(address, &host, pin.clone()).await?;
    assert!(
        rendezvous::join(address, &unrelated, pin.clone(), &cert(&host)?)
            .await
            .is_err()
    );
    assert!(
        rendezvous::join(address, &client, cert(&host)?, &cert(&host)?)
            .await
            .is_err()
    );
    let responder = async {
        let (mut connection, control) = inner.accept_stream(pending.wait().await?).await?;
        assert!(control);
        assert_eq!(protocol::read::<u32>(&mut connection).await?, 42);
        protocol::write(&mut connection, &43u32).await
    };
    let initiator = async {
        let tunnel = rendezvous::join(address, &client, pin.clone(), &cert(&host)?).await?;
        let mut connection = signaling::connect_stream(tunnel, &client, cert(&host)?).await?;
        protocol::write(&mut connection, &42u32).await?;
        assert_eq!(protocol::read::<u32>(&mut connection).await?, 43);
        Ok(())
    };
    let result = timeout(std::time::Duration::from_secs(5), async {
        tokio::try_join!(responder, initiator)
    })
    .await?;
    result?;
    let wrong_endpoint = SignalingServer::new(
        &unrelated,
        vec![Trust {
            certificate: cert(&client)?,
            control: true,
        }],
    )?;
    let delayed_host = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let pending = rendezvous::register(address, &host, pin.clone()).await?;
        assert!(
            wrong_endpoint
                .accept_stream(pending.wait().await?)
                .await
                .is_err()
        );
        Ok::<_, anyhow::Error>(())
    };
    let retrying_client = async {
        let host_pin = cert(&host)?;
        let tunnel = rendezvous::join(address, &client, pin.clone(), &host_pin).await?;
        assert!(
            signaling::connect_stream(tunnel, &client, host_pin)
                .await
                .is_err()
        );
        Ok(())
    };
    timeout(std::time::Duration::from_secs(5), async {
        tokio::try_join!(delayed_host, retrying_client)
    })
    .await??;
    broker.abort();
    Ok(())
}
