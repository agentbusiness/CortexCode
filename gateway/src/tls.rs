//! The wildcard certificate for `*.<domain>` (and the bare domain): from Let's Encrypt over DNS-01
//! by `lego` (pluggable DNS providers by name, `cloudflare` first), renewed when 30 days are left,
//! or files the operator renews by other means. A new certificate is taken without a restart.

use crate::config::{Acme, Config};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// How often renewal is tried (lego renews only when 30 days or fewer are left).
const RENEW_EVERY: Duration = Duration::from_secs(12 * 3600);

#[derive(Debug, Default)]
pub struct Certs {
    current: Mutex<Option<Arc<CertifiedKey>>>,
    loaded: Mutex<Option<SystemTime>>,
}

impl ResolvesServerCert for Certs {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.current.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
}

/// Where the certificate and key are: the operator's files, or lego's
/// (`<data>/acme/certificates/_.<domain>.crt` and `.key`).
pub fn files(config: &Config) -> (PathBuf, PathBuf) {
    match (&config.cert_file, &config.key_file) {
        (Some(cert), Some(key)) => (cert.clone(), key.clone()),
        _ => {
            let dir = config.data_dir.join("acme").join("certificates");
            (dir.join(format!("_.{}.crt", config.domain)), dir.join(format!("_.{}.key", config.domain)))
        }
    }
}

fn load(cert: &Path, key: &Path) -> Result<CertifiedKey, String> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert).map_err(|e| format!("{}: {e}", cert.display()))?.collect::<Result<_, _>>().map_err(|e| format!("{}: {e}", cert.display()))?;
    if chain.is_empty() {
        return Err(format!("{} holds no certificate", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{}: {e}", key.display()))?;
    let signing = rustls::crypto::ring::sign::any_supported_type(&key).map_err(|e| format!("the certificate's key is not usable: {e}"))?;
    Ok(CertifiedKey::new(chain, signing))
}

impl Certs {
    /// Read the files again when they changed since the last read.
    pub fn reload(&self, config: &Config) -> Result<bool, String> {
        let (cert, key) = files(config);
        let modified = std::fs::metadata(&cert).and_then(|meta| meta.modified()).map_err(|_| format!("no certificate at {} yet", cert.display()))?;
        let known = *self.loaded.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if known == Some(modified) {
            return Ok(false);
        }
        let certified = load(&cert, &key)?;
        *self.current.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(certified));
        *self.loaded.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(modified);
        Ok(true)
    }

    pub fn ready(&self) -> bool {
        self.current.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_some()
    }
}

/// lego's command for this gateway: `run` the first time, `renew` after.
fn lego(acme: &Acme, config: &Config, first: bool) -> Result<(), String> {
    if !acme.accept_tos {
        return Err("set [acme] accept_tos = true once you accept the certificate authority's terms".to_owned());
    }
    let path = config.data_dir.join("acme");
    let mut command = Command::new(&acme.lego);
    command.arg("--accept-tos").arg("--email").arg(&acme.email).arg("--dns").arg(&acme.dns);
    command.arg("--domains").arg(format!("*.{}", config.domain)).arg("--domains").arg(&config.domain);
    command.arg("--path").arg(&path);
    if acme.staging {
        command.arg("--server").arg("https://acme-staging-v02.api.letsencrypt.org/directory");
    }
    if first {
        command.arg("run");
    } else {
        command.arg("renew").arg("--days").arg("30");
    }
    let output = command.output().map_err(|e| format!("cannot run {}: {e}", acme.lego.display()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("lego failed: {}", String::from_utf8_lossy(&output.stderr).trim()))
    }
}

/// The certificate now (issued first when there is none), then renewed and reloaded for as long
/// as the gateway runs.
pub fn keep(config: Config, certs: Arc<Certs>) {
    tokio::spawn(async move {
        loop {
            let first = !files(&config).0.is_file();
            if let Some(acme) = config.acme.clone().filter(|_| config.cert_file.is_none()) {
                let run_config = config.clone();
                let outcome = tokio::task::spawn_blocking(move || lego(&acme, &run_config, first)).await.unwrap_or_else(|e| Err(e.to_string()));
                if let Err(why) = outcome {
                    tracing::error!(%why, "the certificate was not issued or renewed");
                }
            }
            match certs.reload(&config) {
                Ok(true) => tracing::info!("certificate loaded"),
                Ok(false) => {}
                Err(why) => tracing::error!(%why, "no certificate to serve with"),
            }
            // Until there is one, try again soon.
            let wait = if certs.ready() { RENEW_EVERY } else { Duration::from_secs(300) };
            tokio::time::sleep(wait).await;
        }
    });
}

/// The TLS configuration that serves whatever certificate is current.
pub fn server_config(certs: Arc<Certs>) -> Result<Arc<rustls::ServerConfig>, String> {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_cert_resolver(certs);
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}
