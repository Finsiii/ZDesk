use std::sync::Arc;

use anyhow::Result;
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, Error, RootCertStore, ServerConfig,
    SignatureScheme,
    client::danger::HandshakeSignatureValid,
    crypto::{CryptoProvider, verify_tls13_signature},
    pki_types::{CertificateDer, UnixTime},
    server::{
        WebPkiClientVerifier,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    version::TLS13,
};

use crate::identity::Identity;

pub(super) const ALPN: &[u8] = b"zdesk-pair/1";
const MAX_CERT_BYTES: usize = 6 * 1024;

pub(super) fn config(identity: &Identity) -> Result<Arc<ServerConfig>> {
    let builder = ServerConfig::builder_with_protocol_versions(&[&TLS13]);
    let verifier = PairingVerifier(builder.crypto_provider().clone());
    let mut config = builder
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(
            vec![identity.certificate.clone()],
            identity.private_key.clone_key(),
        )?;
    config.alpn_protocols.push(ALPN.to_vec());
    config.send_tls13_tickets = 0;
    Ok(Arc::new(config))
}

#[derive(Debug)]
struct PairingVerifier(Arc<CryptoProvider>);

impl ClientCertVerifier for PairingVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        leaf: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        if !intermediates.is_empty() || leaf.len() > MAX_CERT_BYTES {
            return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
        }
        // WebPKI validates a prospective peer. The TLS transcript proves this key
        // is theirs, and the invitation still controls trust in the desktop ALPN.
        let mut roots = RootCertStore::empty();
        roots.add(leaf.clone())?;
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), self.0.clone())
            .build()
            .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))?;
        verifier.verify_client_cert(leaf, intermediates, now)
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
