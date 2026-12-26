//! TLS termination for plugin HTTP handlers on the game port (`soulshale.network` 1.8).

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{self, ServerConfig};

/// Maximum size of a PEM certificate chain or private key file loaded at startup (1 MiB).
pub const MAX_PEM_BYTES: usize = 1 << 20;

/// TLS acceptor shared by the game port's listener tasks when `network.tls-cert` and
/// `network.tls-key` are configured.
#[derive(Clone)]
pub struct HttpTls {
    acceptor: tokio_rustls::TlsAcceptor,
}

impl std::fmt::Debug for HttpTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpTls").finish_non_exhaustive()
    }
}

#[allow(
    deprecated,
    reason = "newer rustls deprecates the ring provider for lacking post-quantum key exchange; \
              matches the existing ring provider used by soulshale-net"
)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn read_pem(path: &Path, what: &str) -> Result<Vec<u8>, String> {
    let limit = u64::try_from(MAX_PEM_BYTES).unwrap_or(u64::MAX);
    // Check metadata before opening so a FIFO does not block startup; metadata() follows
    // symlinks so certbot fullchain.pem / privkey.pem links continue to work.
    let pre = soulshale_platform::fs::metadata(path)
        .map_err(|e| format!("cannot inspect network.{what} ({}): {e}", path.display()))?;
    if !pre.is_file() {
        return Err(format!(
            "network.{what} ({}) is not a regular file",
            path.display()
        ));
    }
    if pre.len() > limit {
        return Err(format!(
            "network.{what} ({}) exceeds {MAX_PEM_BYTES} bytes",
            path.display()
        ));
    }
    let file = soulshale_platform::fs::File::open(path)
        .map_err(|e| format!("cannot open network.{what} ({}): {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot inspect network.{what} ({}): {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "network.{what} ({}) is not a regular file",
            path.display()
        ));
    }
    if meta.len() > limit {
        return Err(format!(
            "network.{what} ({}) exceeds {MAX_PEM_BYTES} bytes",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read network.{what} ({}): {e}", path.display()))?;
    if bytes.len() > MAX_PEM_BYTES {
        return Err(format!(
            "network.{what} ({}) exceeds {MAX_PEM_BYTES} bytes",
            path.display()
        ));
    }
    Ok(bytes)
}

impl HttpTls {
    /// Loads a PEM certificate chain (`fullchain`) and matching private key from disk.
    pub fn load_pem(cert_path: &Path, key_path: &Path) -> Result<Self, String> {
        let cert_pem = read_pem(cert_path, "tls-cert")?;
        let key_pem = read_pem(key_path, "tls-key")?;
        Self::from_pem_slices(&cert_pem, &key_pem)
    }

    /// Builds a TLS acceptor from PEM-encoded certificate chain and private key bytes.
    pub(crate) fn from_pem_slices(cert_pem: &[u8], key_pem: &[u8]) -> Result<Self, String> {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
            .map(|res| {
                res.map(CertificateDer::into_owned)
                    .map_err(|e| format!("invalid network.tls-cert PEM: {e}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if certs.is_empty() {
            return Err("network.tls-cert contains no PEM certificates".into());
        }
        let key = PrivateKeyDer::from_pem_slice(key_pem)
            .map_err(|e| format!("invalid network.tls-key PEM: {e}"))?;
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS configuration failed: {e}"))?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| format!("network.tls-cert and network.tls-key do not match: {e}"))?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            acceptor: tokio_rustls::TlsAcceptor::from(Arc::new(config)),
        })
    }

    /// Completes the TLS handshake on an incoming game-port TCP stream.
    pub(crate) async fn accept(
        &self,
        stream: soulshale_platform::net::TcpStream,
    ) -> std::io::Result<tokio_rustls::server::TlsStream<soulshale_platform::net::TcpStream>> {
        self.acceptor.accept(stream).await
    }
}
