use std::time::Duration;

use anyhow::Result;
use tokio::{net::TcpListener, time::timeout};
use zdesk_core::{
    identity::{Identity, decode_certificate},
    rtc::{ConnectionType, MAX_WORKSPACE_RECORD_BYTES, WorkspaceAccess, WorkspaceSession},
    signaling::{self, SessionGrant, SignalingServer, Trust, WorkspaceTrust},
};

#[tokio::test]
async fn workspace_access_is_independent_from_desktop_control() -> Result<()> {
    let host = Identity::generate()?;
    let controller = Identity::generate()?;
    let workspace_user = Identity::generate()?;
    let pin = decode_certificate(&host.public())?;
    let access = WorkspaceAccess {
        metrics: true,
        ..WorkspaceAccess::default()
    };
    let server = SignalingServer::with_workspace(
        &host,
        vec![Trust {
            certificate: decode_certificate(&controller.public())?,
            control: true,
        }],
        vec![WorkspaceTrust {
            certificate: decode_certificate(&workspace_user.public())?,
            access,
        }],
    )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let host_cert = host.public();
    let accept = tokio::spawn(async move {
        let first = server.accept_session(listener.accept().await?.0).await?;
        assert_eq!(
            first.1,
            SessionGrant::Desktop {
                control: true,
                audio: false
            }
        );
        assert!(
            server
                .accept_session(listener.accept().await?.0)
                .await
                .is_err()
        );
        assert!(
            server
                .accept_session(listener.accept().await?.0)
                .await
                .is_err()
        );
        Ok::<_, anyhow::Error>(())
    });
    timeout(Duration::from_secs(8), async {
        signaling::connect(address, &controller, pin.clone()).await?;
        let _ = signaling::connect(address, &workspace_user, pin).await;
        assert!(
            WorkspaceSession::connect_profile(address, &controller, &host_cert)
                .await
                .is_err()
        );
        accept.await??;
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

#[tokio::test]
async fn workspace_only_host_sends_bounded_ordered_records_and_closes_the_lease() -> Result<()> {
    let host = Identity::generate()?;
    let client = Identity::generate()?;
    let access = WorkspaceAccess {
        files: true,
        files_read_only: true,
        terminal: true,
        ..WorkspaceAccess::default()
    };
    let server = SignalingServer::with_workspace(
        &host,
        vec![],
        vec![WorkspaceTrust {
            certificate: decode_certificate(&client.public())?,
            access,
        }],
    )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let host_cert = host.public();
    let accept = async {
        let (socket, grant) = server.accept_session(listener.accept().await?.0).await?;
        assert_eq!(grant, SessionGrant::Workspace { access });
        WorkspaceSession::accept(socket, access).await
    };
    let (mut host, mut client) = timeout(Duration::from_secs(15), async {
        tokio::try_join!(
            accept,
            WorkspaceSession::connect_profile(address, &client, &host_cert)
        )
    })
    .await??;
    assert_eq!(client.access, access);
    assert_eq!(client.connection_type, ConnectionType::Lan);
    assert!(
        client
            .send(&vec![0; MAX_WORKSPACE_RECORD_BYTES + 1])
            .await
            .is_err()
    );
    assert!(client.send(&[]).await.is_err());
    let largest = vec![7; MAX_WORKSPACE_RECORD_BYTES];
    client.send(b"first").await?;
    client.send(&largest).await?;
    assert_eq!(
        timeout(Duration::from_secs(3), host.receive()).await??,
        b"first"[..]
    );
    assert_eq!(
        timeout(Duration::from_secs(3), host.receive()).await??,
        largest
    );
    host.send(b"response").await?;
    assert_eq!(
        timeout(Duration::from_secs(3), client.receive()).await??,
        b"response"[..]
    );
    client.close().await?;
    assert!(
        timeout(Duration::from_secs(3), host.receive())
            .await?
            .is_err()
    );
    host.close().await
}
