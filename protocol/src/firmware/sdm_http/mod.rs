//! Panasonic SDM HTTPS client with pinned private CA, RFC 2617 MD5 HTTP Digest auth,
//! authenticated HTTP(S) `CONNECT` / `SOCKS5` tunnels, and automatic `Range` chunked resume.

mod digest;
mod proxy;
mod response;
mod tls;

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use open_audioctl_transport::redact_url_userinfo;
use openssl::ssl::SslConnector;

pub use digest::{build_digest_header, hex_lower, md5_hex, parse_digest_challenge};

use super::FirmwareError;
use tls::{build_sdm_tls_connector, sdm_raw_get};

/// Maximum response body size for Panasonic SDM metadata/XML requests (`1 MiB`).
pub const MAX_SDM_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum size for Panasonic SDM firmware/voice-pack binary downloads and local images (`32 MiB`).
pub const MAX_SDM_FIRMWARE_BYTES: usize = 32 * 1024 * 1024;

const SDM_RANGE_CHUNK_SMALL: u64 = 8 * 1024;
const SDM_RANGE_CHUNK_LARGE: u64 = 64 * 1024;
const SDM_MAX_CHUNK_RETRIES: u8 = 3;

/// Parameters for a Panasonic/Technics SDM HTTPS GET request with pinned private CA and HTTP Digest auth.
///
/// [`fmt::Debug`] redacts password and proxy userinfo.
pub struct SdmGetRequest<'a> {
    /// Target HTTPS URL.
    pub url: &'a str,
    /// Allowed target hostname (`appsdmvchk.svrpf.jp` or `appsdmfdl.svrpf.jp`).
    pub allowed_host: &'a str,
    /// Path to pinned Panasonic CA certificate PEM (`sdmcacert.pem`).
    pub ca_cert_path: &'a Path,
    /// HTTP Digest username.
    pub username: &'a str,
    /// HTTP Digest password.
    pub password: &'a str,
    /// Panasonic SDM `User-Agent` header.
    pub user_agent: &'a str,
    /// Panasonic SDM `x-ID` header.
    pub x_id: &'a str,
    /// Optional HTTP, HTTPS, SOCKS5 or SOCKS5H proxy URL, or legacy HTTP `host:port`.
    pub proxy: Option<&'a str>,
    /// Hard upper bound on response body bytes (`MAX_SDM_RESPONSE_BYTES` or `MAX_SDM_FIRMWARE_BYTES`).
    pub max_bytes: usize,
    /// Optional expected payload size from SDM XML metadata, verified against `Content-Length` before reading body.
    pub expected_size: Option<u64>,
}

impl SdmGetRequest<'_> {
    fn proxy_spec(&self) -> Result<Option<proxy::ProxySpec>, FirmwareError> {
        self.proxy
            .filter(|raw| !raw.trim().is_empty())
            .map(proxy::parse_proxy_spec)
            .transpose()
    }
}

impl fmt::Debug for SdmGetRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SdmGetRequest")
            .field("allowed_host", &self.allowed_host)
            .field("proxy", &self.proxy.map(|_| "[redacted]"))
            .field("max_bytes", &self.max_bytes)
            .field("expected_size", &self.expected_size)
            .finish_non_exhaustive()
    }
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), FirmwareError> {
    if cancel.load(Ordering::Acquire) {
        return Err(FirmwareError::Cancelled("operation cancelled".to_owned()));
    }
    Ok(())
}

/// Split an `https://host[:port]/path` URL into `(host, port, path)`.
///
/// # Errors
///
/// Returns [`FirmwareError::InvalidArgs`] if the URL is not HTTPS or lacks a valid host/port.
pub fn parse_https_url(url: &str) -> Result<(String, u16, String), FirmwareError> {
    let rest = url.strip_prefix("https://").ok_or_else(|| {
        FirmwareError::InvalidArgs(format!(
            "non-HTTPS URL rejected: {}",
            redact_url_userinfo(url)
        ))
    })?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(FirmwareError::InvalidArgs("URL missing host".to_owned()));
    }
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (
            h.to_owned(),
            p.parse::<u16>().map_err(|_| {
                FirmwareError::InvalidArgs(format!("invalid port in {}", redact_url_userinfo(url)))
            })?,
        ),
        None => (host_port.to_owned(), 443),
    };
    if host.is_empty() {
        return Err(FirmwareError::InvalidArgs("URL missing host".to_owned()));
    }
    Ok((host, port, path.to_owned()))
}

/// Compute lowercase 8-char hex IEEE 802.3 CRC-32 (matching Panasonic SDM `<URI crc="…">`).
#[must_use]
pub fn crc32_hex(data: &[u8]) -> String {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    format!("{:08x}", !crc)
}

/// Perform an HTTPS GET against Panasonic's SDM server (`appsdmvchk.svrpf.jp` / `appsdmfdl.svrpf.jp`)
/// using ONLY the pinned Panasonic CA certificate, explicit `CN=*.svrpf.jp` verification,
/// RFC 2617 MD5 HTTP Digest Authentication, optional HTTP(S) `CONNECT`/`SOCKS5` proxy, and automatic
/// `Range` chunked resume when direct TCP stalls mid-transfer.
///
/// # Errors
///
/// Returns [`FirmwareError`] on invalid URL/host, TLS verification failure, auth failure,
/// cancellation, or I/O error.
pub fn sdm_https_get_blocking<F>(
    req: &SdmGetRequest<'_>,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<Vec<u8>, FirmwareError>
where
    F: FnMut(u64, Option<u64>),
{
    check_cancelled(cancel)?;
    let (host, port, path) = parse_https_url(req.url)?;
    if host != req.allowed_host {
        return Err(FirmwareError::Verification(format!(
            "SDM host mismatch: got {host}, expected {}",
            req.allowed_host
        )));
    }
    let max_bytes = req.max_bytes.min(MAX_SDM_FIRMWARE_BYTES);
    if max_bytes == 0 {
        return Err(FirmwareError::InvalidArgs(
            "SDM max_bytes must be greater than zero".to_owned(),
        ));
    }
    let max_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if let Some(expected) = req.expected_size
        && expected > max_u64
    {
        return Err(FirmwareError::Verification(format!(
            "SDM expected XML size ({expected} B) exceeds maximum allowed size ({max_bytes} B)"
        )));
    }

    let connector = build_sdm_tls_connector(req.ca_cert_path)?;
    let target = SdmEndpoint {
        host: &host,
        port,
        path: &path,
        user_agent: req.user_agent,
        x_id: req.x_id,
        proxy: req.proxy_spec()?,
    };

    let mut auth_header = match fetch_sdm_digest_auth(
        &connector,
        &target,
        req,
        max_bytes,
        req.expected_size,
        cancel,
    )? {
        SdmAuthStep::DirectBody(body) => {
            on_progress(body.len() as u64, Some(body.len() as u64));
            return Ok(body);
        }
        SdmAuthStep::AuthHeader(hdr) => hdr,
    };

    match sdm_raw_get(
        &connector,
        &target,
        Some(&auth_header),
        None,
        max_bytes,
        req.expected_size,
        cancel,
        &mut on_progress,
    )? {
        RawHttpOutcome::Complete(resp) => {
            if resp.status != 200 {
                return Err(FirmwareError::Network(format!(
                    "SDM authenticated GET returned HTTP {}",
                    resp.status
                )));
            }
            if let Some(expected) = resp.content_length
                && (resp.body.len() as u64) < expected
            {
                return sdm_resume_with_ranges(
                    &connector,
                    &target,
                    req,
                    &mut auth_header,
                    resp.body,
                    expected,
                    max_bytes,
                    cancel,
                    &mut on_progress,
                );
            }
            Ok(resp.body)
        }
        RawHttpOutcome::Interrupted {
            status: 200,
            content_length: Some(expected),
            partial_body,
            ..
        } if expected > 0 => sdm_resume_with_ranges(
            &connector,
            &target,
            req,
            &mut auth_header,
            partial_body,
            expected,
            max_bytes,
            cancel,
            &mut on_progress,
        ),
        RawHttpOutcome::Interrupted { err, .. } => Err(err),
    }
}

enum SdmAuthStep {
    DirectBody(Vec<u8>),
    AuthHeader(String),
}

fn fetch_sdm_digest_auth(
    connector: &SslConnector,
    target: &SdmEndpoint<'_>,
    req: &SdmGetRequest<'_>,
    max_bytes: usize,
    expected_size: Option<u64>,
    cancel: &AtomicBool,
) -> Result<SdmAuthStep, FirmwareError> {
    let first = match sdm_raw_get(
        connector,
        target,
        None,
        None,
        max_bytes,
        expected_size,
        cancel,
        &mut |_, _| {},
    )? {
        RawHttpOutcome::Complete(r) => r,
        RawHttpOutcome::Interrupted { err, .. } => return Err(err),
    };
    if first.status == 200 {
        return Ok(SdmAuthStep::DirectBody(first.body));
    }
    if first.status != 401 {
        return Err(FirmwareError::Network(format!(
            "SDM server returned unexpected HTTP {}",
            first.status
        )));
    }
    let www_auth = first
        .www_authenticate
        .as_deref()
        .ok_or_else(|| FirmwareError::Network("SDM 401 missing WWW-Authenticate".to_owned()))?;
    let (realm, nonce) = parse_digest_challenge(www_auth)?;
    let hdr = build_digest_header(
        req.username,
        req.password,
        &realm,
        &nonce,
        "GET",
        target.path,
    )?;
    Ok(SdmAuthStep::AuthHeader(hdr))
}

fn append_bounded_chunk(
    collected: &mut Vec<u8>,
    chunk: &[u8],
    chunk_max_bytes: usize,
    max_bytes: usize,
) -> Result<(), FirmwareError> {
    let take = chunk.len().min(chunk_max_bytes);
    if take == 0 || collected.len().saturating_add(take) > max_bytes {
        return Err(FirmwareError::Verification(format!(
            "SDM download exceeded maximum allowed size ({max_bytes} B)"
        )));
    }
    collected.extend_from_slice(&chunk[..take]);
    Ok(())
}

fn refresh_range_digest_auth(
    www_authenticate: Option<&str>,
    req: &SdmGetRequest<'_>,
    path: &str,
) -> Result<String, FirmwareError> {
    let www_auth = www_authenticate.ok_or_else(|| {
        FirmwareError::Network("SDM 401 missing WWW-Authenticate on Range".to_owned())
    })?;
    let (realm, nonce) = parse_digest_challenge(www_auth)?;
    build_digest_header(req.username, req.password, &realm, &nonce, "GET", path)
}

#[expect(
    clippy::too_many_arguments,
    reason = "resumes an interrupted SDM download over HTTP Range chunks with Digest re-auth"
)]
fn sdm_resume_with_ranges<F>(
    connector: &SslConnector,
    target: &SdmEndpoint<'_>,
    req: &SdmGetRequest<'_>,
    auth_header: &mut String,
    mut collected: Vec<u8>,
    total: u64,
    max_bytes: usize,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<Vec<u8>, FirmwareError>
where
    F: FnMut(u64, Option<u64>),
{
    let max_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if total > max_u64 || collected.len() > max_bytes {
        return Err(FirmwareError::Verification(format!(
            "SDM download size ({total} B) exceeds maximum allowed size ({max_bytes} B)"
        )));
    }
    if let Some(expected) = req.expected_size
        && total != expected
    {
        return Err(FirmwareError::Verification(format!(
            "SDM Content-Length ({total} B) does not match expected XML size ({expected} B)"
        )));
    }

    let mut chunk_size = if (collected.len() as u64) < 16 * 1024 {
        SDM_RANGE_CHUNK_SMALL
    } else {
        SDM_RANGE_CHUNK_LARGE
    };
    let mut retries = 0u8;
    let mut auth_retries = 0u8;

    while (collected.len() as u64) < total {
        check_cancelled(cancel)?;
        let start = collected.len() as u64;
        let end = start
            .saturating_add(chunk_size)
            .saturating_sub(1)
            .min(total - 1);
        let remaining_cap = max_bytes.saturating_sub(collected.len());
        let expected_chunk = usize::try_from(end - start + 1).unwrap_or(remaining_cap);
        let chunk_max_bytes = expected_chunk.min(remaining_cap);
        let outcome = sdm_raw_get(
            connector,
            target,
            Some(auth_header.as_str()),
            Some((start, end)),
            chunk_max_bytes.max(1),
            None,
            cancel,
            &mut |_, _| {},
        )?;
        match outcome {
            RawHttpOutcome::Complete(resp) if resp.status == 206 => {
                if resp.body.is_empty() {
                    return Err(FirmwareError::Network(
                        "SDM 206 returned empty range chunk".to_owned(),
                    ));
                }
                append_bounded_chunk(&mut collected, &resp.body, chunk_max_bytes, max_bytes)?;
                retries = 0;
                auth_retries = 0;
                on_progress(collected.len() as u64, Some(total));
            }
            RawHttpOutcome::Complete(resp) if resp.status == 401 => {
                auth_retries = auth_retries.saturating_add(1);
                if auth_retries > SDM_MAX_CHUNK_RETRIES {
                    return Err(FirmwareError::Network(
                        "SDM rejected Digest authentication repeatedly (HTTP 401) during Range resume"
                            .to_owned(),
                    ));
                }
                *auth_header =
                    refresh_range_digest_auth(resp.www_authenticate.as_deref(), req, target.path)?;
            }
            RawHttpOutcome::Complete(resp) => {
                return Err(FirmwareError::Network(format!(
                    "SDM server interrupted download and rejected Range resume (HTTP {}); configure proxy in technics-sdm.json or HTTPS_PROXY",
                    resp.status
                )));
            }
            RawHttpOutcome::Interrupted {
                status: 206,
                partial_body,
                ..
            } if !partial_body.is_empty() => {
                append_bounded_chunk(&mut collected, &partial_body, chunk_max_bytes, max_bytes)?;
                chunk_size = SDM_RANGE_CHUNK_SMALL;
                retries = 0;
                on_progress(collected.len() as u64, Some(total));
            }
            RawHttpOutcome::Interrupted { err, .. } => {
                retries = retries.saturating_add(1);
                chunk_size = SDM_RANGE_CHUNK_SMALL;
                if retries > SDM_MAX_CHUNK_RETRIES {
                    return Err(FirmwareError::Network(format!(
                        "SDM download interrupted at {start}/{total} B ({err}); configure proxy in technics-sdm.json or HTTPS_PROXY"
                    )));
                }
            }
        }
    }
    Ok(collected)
}

struct RawHttpResponse {
    status: u16,
    content_length: Option<u64>,
    www_authenticate: Option<String>,
    body: Vec<u8>,
}

enum RawHttpOutcome {
    Complete(RawHttpResponse),
    Interrupted {
        status: u16,
        content_length: Option<u64>,
        partial_body: Vec<u8>,
        err: FirmwareError,
    },
}

struct SdmEndpoint<'a> {
    host: &'a str,
    port: u16,
    path: &'a str,
    user_agent: &'a str,
    x_id: &'a str,
    proxy: Option<proxy::ProxySpec>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_crc32_and_redacts_request_debug() {
        assert_eq!(crc32_hex(b"123456789"), "cbf43926");

        let req = SdmGetRequest {
            url: "https://appsdmvchk.svrpf.jp/pinfo/EAH-AZ100/",
            allowed_host: "appsdmvchk.svrpf.jp",
            ca_cert_path: Path::new("/tmp/sdmcacert.pem"),
            username: "u",
            password: "super-secret-value",
            user_agent: "EAH-AZ100 BT_00104000",
            x_id: "FFFFFFFFFFFF",
            proxy: Some("http://alice:proxy-secret@127.0.0.1:8080"),
            max_bytes: MAX_SDM_RESPONSE_BYTES,
            expected_size: None,
        };
        for proxy in [
            "https://proxy.test/?token=proxy-query",
            "user:proxy-query@localhost:80",
        ] {
            assert!(
                !format!(
                    "{:?}",
                    SdmGetRequest {
                        proxy: Some(proxy),
                        ..req
                    }
                )
                .contains("proxy-query")
            );
        }
        let dbg = format!("{req:?}");
        assert!(!dbg.contains("super-secret-value"));
        assert!(!dbg.contains("proxy-secret"));
    }
}
