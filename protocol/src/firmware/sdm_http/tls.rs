//! Pinned-CA OpenSSL connector, peer CN verification, and single-request SDM HTTPS transport.

use std::fmt::Write as _;
use std::io::Write as _;
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};
use openssl::x509::X509;
use openssl::x509::store::X509StoreBuilder;
use openssl::x509::verify::X509VerifyFlags;

use super::proxy::connect_sdm_tcp;
use super::response::read_http_response;
use super::{RawHttpOutcome, SdmEndpoint, check_cancelled};
use crate::firmware::FirmwareError;

pub(super) fn build_sdm_tls_connector(ca_cert_path: &Path) -> Result<SslConnector, FirmwareError> {
    let pem = std::fs::read(ca_cert_path).map_err(|e| {
        FirmwareError::ConfigMissing(format!("failed to read Panasonic CA cert: {e}"))
    })?;
    let ca_cert = X509::from_pem(&pem)
        .map_err(|e| FirmwareError::Verification(format!("invalid Panasonic CA PEM: {e}")))?;

    let mut store_builder = X509StoreBuilder::new()
        .map_err(|e| FirmwareError::Network(format!("TLS store builder: {e}")))?;
    store_builder
        .add_cert(ca_cert)
        .map_err(|e| FirmwareError::Network(format!("TLS add CA cert: {e}")))?;
    // Panasonic's legacy 2015 Appliance Secure CA is X.509v1 (no BasicConstraints), so we
    // verify the full signature chain strictly against this single pinned CA without X509_STRICT.
    let mut builder = SslConnector::builder(SslMethod::tls_client())
        .map_err(|e| FirmwareError::Network(format!("TLS connector init: {e}")))?;
    builder.set_cert_store(store_builder.build());
    builder.set_verify(SslVerifyMode::PEER);
    builder
        .verify_param_mut()
        .clear_flags(X509VerifyFlags::X509_STRICT)
        .map_err(|e| FirmwareError::Network(format!("TLS verify flags: {e}")))?;
    Ok(builder.build())
}

#[expect(
    clippy::too_many_arguments,
    reason = "performs one bounded SDM HTTPS GET with optional Digest auth and byte-range parameters"
)]
pub(super) fn sdm_raw_get<F>(
    connector: &SslConnector,
    ep: &SdmEndpoint<'_>,
    authorization: Option<&str>,
    range: Option<(u64, u64)>,
    max_bytes: usize,
    expected_size: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<RawHttpOutcome, FirmwareError>
where
    F: FnMut(u64, Option<u64>),
{
    check_cancelled(cancel)?;
    let tcp = connect_sdm_tcp(ep.host, ep.port, ep.proxy)?;

    let mut cfg = connector
        .configure()
        .map_err(|e| FirmwareError::Network(format!("TLS configure: {e}")))?;
    // Leaf cert CN=*.svrpf.jp lacks a SAN extension; verify chain + CN explicitly below.
    cfg.set_verify_hostname(false);
    let mut tls = cfg
        .connect(ep.host, tcp)
        .map_err(|e| FirmwareError::Network(format!("TLS handshake {}: {e}", ep.host)))?;

    verify_sdm_peer_cn(&tls, ep.host)?;

    let mut req_buf = String::with_capacity(320);
    let _ = write!(
        req_buf,
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nx-ID: {}\r\nConnection: close\r\n",
        ep.path, ep.host, ep.user_agent, ep.x_id
    );
    if let Some((start, end)) = range {
        let _ = write!(req_buf, "Range: bytes={start}-{end}\r\n");
    }
    if let Some(auth) = authorization {
        let _ = write!(req_buf, "Authorization: {auth}\r\n");
    }
    req_buf.push_str("\r\n");

    tls.write_all(req_buf.as_bytes())
        .map_err(|e| FirmwareError::Network(format!("HTTPS write failed: {e}")))?;
    tls.flush()
        .map_err(|e| FirmwareError::Network(format!("HTTPS flush failed: {e}")))?;

    read_http_response(&mut tls, max_bytes, expected_size, cancel, on_progress)
}

fn verify_sdm_peer_cn(
    tls: &openssl::ssl::SslStream<TcpStream>,
    host: &str,
) -> Result<(), FirmwareError> {
    let cert = tls.ssl().peer_certificate().ok_or_else(|| {
        FirmwareError::Verification("SDM peer presented no certificate".to_owned())
    })?;
    let cn = cert
        .subject_name()
        .entries_by_nid(openssl::nid::Nid::COMMONNAME)
        .next()
        .map_or_default(|e| String::from_utf8_lossy(e.data().as_slice()).into_owned());
    let matches = cn.eq_ignore_ascii_case(host)
        || cn
            .strip_prefix("*.")
            .is_some_and(|suffix| host.ends_with(&format!(".{suffix}")));
    if !matches {
        return Err(FirmwareError::Verification(format!(
            "SDM certificate CN '{cn}' does not match host '{host}'"
        )));
    }
    Ok(())
}
