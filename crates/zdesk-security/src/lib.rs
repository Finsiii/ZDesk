use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use rcgen::{CertificateParams, ExtendedKeyUsagePurpose, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};

pub const SERVER_NAME: &str = "zdesk.invalid";
const MAX_IDENTITY_BYTES: u64 = 16 * 1024;

pub struct Identity {
    certificate: CertificateDer<'static>,
    private_key: PrivateKeyDer<'static>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityFile {
    certificate: String,
    key: String,
}

pub fn decode_certificate(public: &str) -> Result<CertificateDer<'static>> {
    let public = public.trim();
    ensure!(
        (1..=8192).contains(&public.len()),
        "invalid certificate size"
    );
    Ok(CertificateDer::from(STANDARD_NO_PAD.decode(public)?))
}

impl Identity {
    pub fn generate() -> Result<Self> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut params = CertificateParams::new(vec![SERVER_NAME.into()])?;
        params.extended_key_usages = vec![
            ExtendedKeyUsagePurpose::ServerAuth,
            ExtendedKeyUsagePurpose::ClientAuth,
        ];
        let cert = params.self_signed(&key)?;
        Ok(Self {
            certificate: cert.der().clone(),
            private_key: PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        })
    }

    pub fn public(&self) -> String {
        STANDARD_NO_PAD.encode(&self.certificate)
    }

    pub fn certificate(&self) -> CertificateDer<'static> {
        self.certificate.clone()
    }

    pub fn tls_credentials(&self) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        (vec![self.certificate()], self.private_key.clone_key())
    }

    pub fn write_new(&self, path: &Path) -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path).context("create private identity file")?;
        let result = (|| -> Result<()> {
            let stored = IdentityFile {
                certificate: self.public(),
                key: STANDARD_NO_PAD.encode(self.private_key.secret_der()),
            };
            serde_json::to_writer(&mut file, &stored)?;
            file.flush()?;
            file.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            drop(file);
            fs::remove_file(path).context("remove incomplete identity file")?;
        }
        result
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(path).context("open private identity file")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = file.metadata()?;
            ensure!(
                metadata.is_file() && metadata.permissions().mode() & 0o077 == 0,
                "private identity must be a regular file with owner-only access"
            );
        }
        let mut data = Vec::new();
        file.take(MAX_IDENTITY_BYTES + 1).read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 <= MAX_IDENTITY_BYTES,
            "private identity exceeds limit"
        );
        let stored: IdentityFile = serde_json::from_slice(&data)?;
        Ok(Self {
            certificate: decode_certificate(&stored.certificate)?,
            private_key: PrivatePkcs8KeyDer::from(STANDARD_NO_PAD.decode(stored.key)?).into(),
        })
    }

    pub fn load_or_generate(path: &Path) -> Result<Self> {
        match Self::load(path) {
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                let identity = Self::generate()?;
                match identity.write_new(path) {
                    Err(error)
                        if error
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) =>
                    {
                        Self::load(path)
                    }
                    Err(error) => Err(error),
                    Ok(()) => Ok(identity),
                }
            }
            existing => existing,
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::*;

    #[test]
    fn refuses_identity_symlinks_and_non_files() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("identity");
        let link = directory.path().join("symlink");
        Identity::generate()?.write_new(&path)?;
        std::os::unix::fs::symlink(&path, &link)?;
        assert!(Identity::load(&link).is_err());
        assert!(Identity::load(directory.path()).is_err());
        assert!(Identity::load(&path).is_ok());
        Ok(())
    }
}
