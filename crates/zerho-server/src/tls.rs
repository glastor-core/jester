use axum::serve::Listener;
use std::fs::File;
use std::io::BufReader;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig as RustlsServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::CertificateDer;
use tokio_rustls::server::TlsStream;
use zerho_core::{ZerhoError, ZerhoResult};

/// Pure-Rust TLS listener (`tokio-rustls` + `ring`) implementing `axum::serve::Listener`
/// for optional local `https://` serving via `[server.https]`.
pub(crate) struct TlsListener {
    inner: TcpListener,
    acceptor: TlsAcceptor,
}

impl TlsListener {
    pub(crate) fn bind(inner: TcpListener, cert_path: &Path, key_path: &Path) -> ZerhoResult<Self> {
        let cert_file = File::open(cert_path).map_err(|err| ZerhoError::Io {
            path: Some(cert_path.to_path_buf()),
            reason: format!("failed to open TLS certificate: {err}"),
        })?;
        let mut cert_reader = BufReader::new(cert_file);
        let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| {
                ZerhoError::Server(format!(
                    "failed to parse TLS certificates from `{}`: {err}",
                    cert_path.display()
                ))
            })?;
        if certs.is_empty() {
            return Err(ZerhoError::Server(format!(
                "no PEM certificates found in `{}`",
                cert_path.display()
            )));
        }

        let key_file = File::open(key_path).map_err(|err| ZerhoError::Io {
            path: Some(key_path.to_path_buf()),
            reason: format!("failed to open TLS private key: {err}"),
        })?;
        let mut key_reader = BufReader::new(key_file);
        let key = rustls_pemfile::private_key(&mut key_reader)
            .map_err(|err| {
                ZerhoError::Server(format!(
                    "failed to parse TLS private key from `{}`: {err}",
                    key_path.display()
                ))
            })?
            .ok_or_else(|| {
                ZerhoError::Server(format!(
                    "no PEM private key found in `{}`",
                    key_path.display()
                ))
            })?;

        // Keep `ring` for portable zero-CMake cross-platform dev TLS (rustls 0.23.48 deprecated it in favor of aws-lc-rs).
        #[allow(deprecated)]
        let provider = Arc::new(ring::default_provider());
        let mut tls_cfg = RustlsServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|err| ZerhoError::Server(format!("invalid TLS protocol config: {err}")))?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|err| ZerhoError::Server(format!("invalid TLS cert/key pair: {err}")))?;
        tls_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];

        Ok(Self {
            inner,
            acceptor: TlsAcceptor::from(Arc::new(tls_cfg)),
        })
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let Ok((tcp, addr)) = self.inner.accept().await else {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                continue;
            };
            match self.acceptor.accept(tcp).await {
                Ok(tls) => return (tls, addr),
                Err(err) => {
                    eprintln!("zerho tls handshake error from {addr}: {err}");
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}
