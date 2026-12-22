//! Connecting to a database (ADR-028). TLS goes by libpq's rules (`sslmode`, `sslrootcert`), as it
//! does for the `pg_dump` that reads the same database, so a URL that reads also deploys.

use crate::live::describe;
use percent_encoding::percent_decode_str;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{WebPkiServerVerifier, verify_server_name};
use rustls::crypto::{self, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, DigitallySignedStruct, RootCertStore, SignatureScheme};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::task::JoinHandle;
use tokio_postgres::config::SslMode;
use tokio_postgres::{Client, Config};
use tokio_postgres_rustls::MakeRustlsConnect;
use x509_cert::certificate::{Certificate, Version};
use x509_cert::der::{Decode, Encode};

/// `sslmode`, weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Mode {
    Disable,
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

/// `sslrootcert`: the certificates that vouch for the server's.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Root {
    /// Those this computer trusts.
    System,
    File(PathBuf),
}

impl Root {
    fn certificates(&self) -> Result<Vec<CertificateDer<'static>>, String> {
        match self {
            Root::System => Ok(rustls_native_certs::load_native_certs().certs),
            Root::File(f) => CertificateDer::pem_file_iter(f)
                .and_then(Iterator::collect)
                .map_err(|e| format!("{}: {e}", f.display())),
        }
    }
}

/// What libpq goes by when the URL does not say.
#[derive(Debug, Default)]
struct Defaults {
    /// `PGSSLMODE`
    mode: Option<String>,
    /// `PGSSLROOTCERT`
    root: Option<String>,
    /// `~/.postgresql/root.crt`, when it is there.
    home_root: Option<PathBuf>,
}

impl Defaults {
    fn of_this_computer() -> Self {
        let var = |name| std::env::var(name).ok();
        let folder = if cfg!(windows) {
            var("APPDATA").map(|d| PathBuf::from(d).join("postgresql"))
        } else {
            var("HOME").map(|d| PathBuf::from(d).join(".postgresql"))
        };
        Self {
            mode: var("PGSSLMODE"),
            root: var("PGSSLROOTCERT"),
            home_root: folder.map(|d| d.join("root.crt")).filter(|f| f.is_file()),
        }
    }
}

/// `sslmode` and `sslrootcert` for `url`, and the URL without them: tokio-postgres knows only
/// some of the modes, and no root certificate.
fn tls_settings(url: &str, d: &Defaults) -> Result<(String, Mode, Option<Root>), String> {
    let (mut mode, mut root) = (d.mode.clone(), d.root.clone());
    // Before the `@` are the user and the password, with any `?` they have.
    let host = url.find('@').map_or(0, |at| at + 1);
    let (base, params) = match url[host..].find('?') {
        Some(at) => (&url[..host + at], &url[host + at + 1..]),
        None => (url, ""),
    };
    let mut rest = Vec::new();
    for p in params.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = p.split_once('=').unwrap_or((p, ""));
        let value = || Some(percent_decode_str(value).decode_utf8_lossy().into_owned());
        match key {
            "sslmode" => mode = value(),
            "sslrootcert" => root = value(),
            _ => rest.push(p),
        }
    }
    let root = root.filter(|r| !r.is_empty());
    let system = root.as_deref() == Some("system");
    let mode = match mode.as_deref() {
        None | Some("") if system => Mode::VerifyFull,
        // `allow` has libpq try without TLS first; here the server's answer decides for both.
        None | Some("" | "allow" | "prefer") => Mode::Prefer,
        Some("disable") => Mode::Disable,
        Some("require") => Mode::Require,
        Some("verify-ca") => Mode::VerifyCa,
        Some("verify-full") => Mode::VerifyFull,
        Some(m) => {
            return Err(format!(
                "sslmode={m} is not one of disable, allow, prefer, require, verify-ca and verify-full"
            ));
        }
    };
    if system && mode != Mode::VerifyFull {
        return Err("sslrootcert=system needs sslmode=verify-full".to_owned());
    }
    let root = match root {
        _ if mode == Mode::Disable => None,
        Some(_) if system => Some(Root::System),
        Some(file) => Some(Root::File(file.into())),
        None if mode >= Mode::Require => d.home_root.clone().map(Root::File),
        None => None,
    };
    if root.is_none() && mode >= Mode::VerifyCa {
        return Err(
            "sslmode=verify-ca and verify-full need the certificates to trust: \
             sslrootcert=<file>, or sslrootcert=system for those this computer trusts"
                .to_owned(),
        );
    }
    let url = match rest.is_empty() {
        true => base.to_owned(),
        false => format!("{base}?{}", rest.join("&")),
    };
    Ok((url, mode, root))
}

/// Checks the server's certificate as far as `sslmode` asks: rustls itself does all or nothing.
#[derive(Debug)]
struct Check {
    /// `None`: any certificate will do.
    chain: Option<Arc<WebPkiServerVerifier>>,
    roots: Vec<CertificateDer<'static>>,
    /// The certificate has to name the host as well (`verify-full`).
    name: bool,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        host: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        use CertificateError::{NotValidForName, NotValidForNameContext, Other};
        use rustls::Error::InvalidCertificate;
        let Some(chain) = &self.chain else {
            return Ok(ServerCertVerified::assertion());
        };
        match chain.verify_server_cert(cert, intermediates, host, ocsp, now) {
            // The name is looked at last, so everything else is in order.
            Err(InvalidCertificate(NotValidForName | NotValidForNameContext { .. }))
                if !self.name => {}
            // The server's own certificate as the root. A self-signed one is mostly an authority's
            // too, and webpki takes no authority for a server.
            Err(InvalidCertificate(Other(_))) if self.roots.iter().any(|r| r == cert) => {
                if self.name {
                    verify_server_name(&ParsedCertificate::try_from(cert)?, host)?;
                }
            }
            checked => return checked,
        }
        Ok(ServerCertVerified::assertion())
    }

    // The signatures are always checked: they show that the server holds the certificate's key.

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        match version_1_key(cert) {
            Some(key) => {
                crypto::verify_tls13_signature_with_raw_key(message, &key, dss, &self.algorithms)
            }
            None => crypto::verify_tls13_signature(message, cert, dss, &self.algorithms),
        }
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The key of a version 1 certificate, which webpki does not read. The PostgreSQL manual's
/// commands for a certificate signed by one's own authority make one with OpenSSL 3.0.
fn version_1_key(cert: &CertificateDer<'_>) -> Option<SubjectPublicKeyInfoDer<'static>> {
    let cert = Certificate::from_der(cert).ok()?.tbs_certificate;
    if cert.version != Version::V1 {
        return None;
    }
    Some(cert.subject_public_key_info.to_der().ok()?.into())
}

fn connector(mode: Mode, root: Option<Root>) -> Result<MakeRustlsConnect, String> {
    let provider = Arc::new(crypto::ring::default_provider());
    let algorithms = provider.signature_verification_algorithms;
    let mut roots = Vec::new();
    let chain = match root {
        None => None,
        Some(r) => {
            let failed = |e: String| format!("sslrootcert: {e}");
            roots = r.certificates().map_err(failed)?;
            let mut store = RootCertStore::empty();
            store.add_parsable_certificates(roots.iter().cloned());
            let chain =
                WebPkiServerVerifier::builder_with_provider(Arc::new(store), provider.clone())
                    .build()
                    .map_err(|e| failed(e.to_string()))?;
            Some(chain)
        }
    };
    let check = Check {
        chain,
        roots,
        name: mode == Mode::VerifyFull,
        algorithms,
    };
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(check))
        .with_no_client_auth();
    Ok(MakeRustlsConnect::new(config))
}

/// A connection at work; ends when its client is dropped.
pub(crate) type Running = JoinHandle<Result<(), tokio_postgres::Error>>;

/// A database to connect to.
pub(crate) struct Target {
    config: Config,
    /// Also for cancelling a query, which makes a connection of its own.
    pub tls: MakeRustlsConnect,
}

impl Target {
    pub fn new(url: &str) -> Result<Self, String> {
        Self::with(url, &Defaults::of_this_computer())
    }

    fn with(url: &str, defaults: &Defaults) -> Result<Self, String> {
        let (url, mode, root) = tls_settings(url, defaults)?;
        let mut config: Config = url.parse().map_err(|e| describe(&e))?;
        config.ssl_mode(match mode {
            Mode::Disable => SslMode::Disable,
            Mode::Prefer => SslMode::Prefer,
            Mode::Require | Mode::VerifyCa | Mode::VerifyFull => SslMode::Require,
        });
        // A Unix socket has no TLS, whatever `sslmode` says.
        #[cfg(unix)]
        if let [tokio_postgres::config::Host::Unix(_)] = config.get_hosts() {
            config.ssl_mode(SslMode::Disable);
        }
        Ok(Self {
            config,
            tls: connector(mode, root)?,
        })
    }

    /// Connects, and runs the connection as a task of the current runtime.
    pub async fn connect(&self) -> Result<(Client, Running), String> {
        let (client, connection) = self
            .config
            .connect(self.tls.clone())
            .await
            .map_err(|e| describe(&e))?;
        Ok((client, tokio::spawn(connection)))
    }
}

/// Connects to `url`, naming the step in the error.
pub(crate) async fn connect(url: &str) -> Result<(Client, Running), String> {
    let connected = async { Target::new(url)?.connect().await };
    connected.await.map_err(|e| format!("connect: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::crypto::ring::sign::any_supported_type;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use rustls::sign::{CertifiedKey, SingleCertAndKey};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Certificates made by `make.sh` in there.
    const TLS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tls");

    /// A server with certificate `cert` and key `key` that lets anyone in; returns its port.
    async fn serve(cert: &str, key: &str) -> u16 {
        let cert = CertificateDer::from_pem_file(format!("{TLS}/{cert}.pem")).unwrap();
        let key = PrivateKeyDer::from_pem_file(format!("{TLS}/{key}.key")).unwrap();
        // A resolver, because `with_single_cert` refuses a version 1 certificate.
        let key = CertifiedKey::new(vec![cert], any_supported_type(&key).unwrap());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(SingleCertAndKey::from(key)));
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await?;
            let mut ssl_request = [0; 8];
            tcp.read_exact(&mut ssl_request).await?;
            tcp.write_all(b"S").await?;
            let mut s = tls.accept(tcp).await?;
            let mut startup = vec![0; s.read_u32().await? as usize - 4];
            s.read_exact(&mut startup).await?;
            // AuthenticationOk, ReadyForQuery
            s.write_all(b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I").await?;
            s.flush().await?;
            s.read_to_end(&mut startup).await
        });
        port
    }

    /// Connects to a server with certificate `cert`, with `params` after the URL.
    fn attempt(cert: &str, params: &str) -> Result<(), String> {
        attempt_with("server", cert, params)
    }

    fn attempt_with(key: &str, cert: &str, params: &str) -> Result<(), String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let url = format!(
                "postgres://app@localhost:{}/shop{params}",
                serve(cert, key).await
            );
            Target::with(&url, &Defaults::default())?
                .connect()
                .await
                .map(drop)
        })
    }

    #[test]
    fn connects_whatever_the_certificate_unless_asked_to_check_it() {
        for cert in ["signed", "elsewhere", "version1", "self-signed"] {
            for params in ["", "?sslmode=allow", "?sslmode=prefer", "?sslmode=require"] {
                assert_eq!(attempt(cert, params), Ok(()), "{cert} {params}");
            }
        }
    }

    #[test]
    fn refuses_a_server_without_the_key_to_its_certificate() {
        for cert in ["signed", "version1", "self-signed"] {
            let e = attempt_with("other", cert, "").unwrap_err();
            assert!(e.contains("BadSignature"), "{cert}: {e}");
        }
    }

    #[test]
    fn checks_the_certificate_against_the_root_it_is_given() {
        let ca = format!("sslrootcert={TLS}/ca.pem");
        let own = format!("sslrootcert={TLS}/self-signed.pem");
        for (cert, params, trusted) in [
            ("signed", format!("?sslmode=verify-full&{ca}"), true),
            ("signed", format!("?sslmode=verify-ca&{ca}"), true),
            ("signed", format!("?sslmode=require&{ca}"), true),
            ("signed", format!("?{ca}"), true),
            // Signed by someone else.
            ("signed", format!("?sslmode=verify-full&{own}"), false),
            ("signed", format!("?sslmode=verify-ca&{own}"), false),
            ("signed", format!("?sslmode=require&{own}"), false),
            ("signed", format!("?{own}"), false),
            ("signed", "?sslrootcert=system".to_owned(), false),
            ("self-signed", format!("?sslmode=verify-ca&{ca}"), false),
            ("self-signed", format!("?{ca}"), false),
            // webpki cannot check a version 1 certificate, so it is not taken on trust.
            ("version1", format!("?sslmode=verify-ca&{ca}"), false),
            // No root certificate there after all.
            ("signed", format!("?sslrootcert={TLS}/nowhere.pem"), false),
            ("signed", format!("?sslrootcert={TLS}/server.key"), false),
            // Another host's certificate: only verify-full looks at the name.
            ("elsewhere", format!("?sslmode=verify-ca&{ca}"), true),
            ("elsewhere", format!("?sslmode=verify-full&{ca}"), false),
            // The server's own certificate as the root; this one names no host.
            ("self-signed", format!("?sslmode=verify-ca&{own}"), true),
            ("self-signed", format!("?sslmode=verify-full&{own}"), false),
        ] {
            let result = attempt(cert, &params);
            assert_eq!(result.is_ok(), trusted, "{cert} {params}: {result:?}");
        }
    }

    #[test]
    fn reads_sslmode_and_sslrootcert_as_libpq_does() {
        let file = |f: &str| Some(Root::File(f.into()));
        let nothing = Defaults::default();
        let read = |params: &str| tls_settings(&format!("postgres://a@h/db{params}"), &nothing);
        let url = |params: &str| format!("postgres://a@h/db{params}");
        assert_eq!(read(""), Ok((url(""), Mode::Prefer, None)));
        assert_eq!(read("?sslmode=allow"), Ok((url(""), Mode::Prefer, None)));
        assert_eq!(read("?sslmode=disable"), Ok((url(""), Mode::Disable, None)));
        // The other parameters stay, and the last of two counts.
        assert_eq!(
            read(
                "?connect_timeout=3&sslmode=require&sslrootcert=/a%20b.pem&options=x&sslmode=verify-ca"
            ),
            Ok((
                url("?connect_timeout=3&options=x"),
                Mode::VerifyCa,
                file("/a b.pem")
            ))
        );
        assert_eq!(
            read("?sslrootcert=system"),
            Ok((url(""), Mode::VerifyFull, Some(Root::System)))
        );
        // A `?` in the password starts no parameters.
        assert_eq!(
            tls_settings("postgres://a:p?w@h/db?sslmode=require", &nothing),
            Ok(("postgres://a:p?w@h/db".to_owned(), Mode::Require, None))
        );
        // Nothing to check against, a mode that would not check, and a mode there is not.
        assert!(
            read("?sslmode=verify-full")
                .unwrap_err()
                .contains("sslrootcert")
        );
        assert!(
            read("?sslmode=require&sslrootcert=system")
                .unwrap_err()
                .contains("verify-full")
        );
        assert!(
            read("?sslmode=sometimes")
                .unwrap_err()
                .contains("sometimes")
        );

        // The URL goes before the environment, and both before the file in the home folder,
        // which counts from `require` on: `prefer` promises nothing.
        let machine = Defaults {
            mode: Some("require".into()),
            root: None,
            home_root: Some("/home/a/.postgresql/root.crt".into()),
        };
        let home = file("/home/a/.postgresql/root.crt");
        let read = |params: &str| tls_settings(&url(params), &machine);
        assert_eq!(read(""), Ok((url(""), Mode::Require, home.clone())));
        assert_eq!(
            read("?sslmode=verify-full"),
            Ok((url(""), Mode::VerifyFull, home))
        );
        assert_eq!(read("?sslmode=prefer"), Ok((url(""), Mode::Prefer, None)));
        assert_eq!(read("?sslmode=disable"), Ok((url(""), Mode::Disable, None)));
        assert_eq!(
            read("?sslrootcert=/b.pem"),
            Ok((url(""), Mode::Require, file("/b.pem")))
        );
        let named = Defaults {
            root: Some("/c.pem".into()),
            ..Default::default()
        };
        assert_eq!(
            tls_settings(&url(""), &named),
            Ok((url(""), Mode::Prefer, file("/c.pem")))
        );
    }

    #[test]
    fn a_failed_connection_says_why() {
        let e = attempt("signed", &format!("?sslrootcert={TLS}/self-signed.pem")).unwrap_err();
        assert!(
            e.contains("TLS handshake") && e.contains("UnknownIssuer"),
            "{e}"
        );
        let e = attempt("signed", "?sslmod=require").unwrap_err();
        assert!(
            e.contains("connection string") && e.contains("sslmod"),
            "{e}"
        );
    }
}
