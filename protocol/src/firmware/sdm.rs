//! Panasonic SDM (`EAH-AZ100`) configuration loader, version comparison, and XML release parser.

use std::cmp::Ordering;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub use open_audioctl_transport::proxy::OPEN_AUDIOCTL_PROXY_ENV;
use open_audioctl_transport::proxy::PROXY_ENV_KEYS;
use quick_xml::Decoder;
use quick_xml::events::Event;
use quick_xml::events::attributes::{AttrError, Attribute};
use quick_xml::reader::Reader;
use serde::Deserialize;

use crate::firmware::FirmwareError;
use crate::firmware::sdm_http::{
    MAX_SDM_RESPONSE_BYTES, SdmGetRequest, parse_https_url, sdm_https_get_blocking,
};
use crate::protocol::commands::TechnicsDeviceIdentity;

/// Filename for optional local Panasonic SDM credentials under `$XDG_CONFIG_HOME/open-audioctl/`.
pub const SDM_CONFIG_FILENAME: &str = "technics-sdm.json";
/// Default filename for the pinned Panasonic CA PEM under `$XDG_CONFIG_HOME/open-audioctl/`.
pub const SDM_DEFAULT_CA_FILENAME: &str = "sdmcacert.pem";
/// Panasonic SDM firmware version check endpoint for `EAH-AZ100`.
pub const SDM_CHECK_URL: &str = "https://appsdmvchk.svrpf.jp/pinfo/EAH-AZ100/";
/// Allowed Panasonic SDM check hostname.
pub const SDM_CHECK_HOST: &str = "appsdmvchk.svrpf.jp";
/// Allowed Panasonic SDM download hostname.
pub const SDM_DOWNLOAD_HOST: &str = "appsdmfdl.svrpf.jp";

/// Local Panasonic SDM credentials and TLS CA path loaded at runtime from `$XDG_CONFIG_HOME/open-audioctl/`.
#[derive(Clone, Deserialize)]
pub struct TechnicsSdmConfig {
    /// HTTP Digest username.
    pub username: String,
    /// HTTP Digest password.
    pub password: String,
    /// Path to pinned Panasonic CA certificate (`sdmcacert.pem`).
    #[serde(default)]
    pub ca_cert_path: PathBuf,
    /// Optional HTTP, HTTPS, SOCKS5 or `SOCKS5h` proxy URL.
    #[serde(default)]
    pub proxy: Option<String>,
}

impl fmt::Debug for TechnicsSdmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TechnicsSdmConfig")
            .field("username", &self.username)
            .field("password", &"[redacted]")
            .field("ca_cert_path", &self.ca_cert_path)
            .field("has_proxy", &self.proxy.is_some())
            .finish()
    }
}

/// Hardware market region used for Panasonic SDM headers and release-notes URLs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TechnicsRegion {
    /// Japan market unit (`model_id == 0x00A0`).
    Japan,
    /// Global market unit (`model_id != 0x00A0`).
    Global,
}

impl TechnicsRegion {
    /// Derive [`TechnicsRegion`] from a probed [`TechnicsDeviceIdentity`].
    #[must_use]
    pub const fn from_identity(id: &TechnicsDeviceIdentity) -> Self {
        if id.is_jp_model() {
            Self::Japan
        } else {
            Self::Global
        }
    }
}

/// Parsed firmware release descriptor from Panasonic SDM XML (`<Target name="BT">`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TechnicsSdmRelease {
    /// Raw SDM `ver` attribute (e.g. `"00104000"`).
    pub raw_version: String,
    /// Formatted display version (e.g. `"1.040"`).
    pub version: String,
    /// Validated `https://appsdmfdl.svrpf.jp/...EAH-AZ100...` download URL.
    pub download_url: String,
    /// Optional expected payload size in bytes (decoded from hex `size` attribute).
    pub size: Option<u64>,
    /// Optional expected lowercase hex IEEE 802.3 CRC-32 (`crc` attribute).
    pub crc: Option<String>,
}

/// Resolve the default `open-audioctl` config directory (`$XDG_CONFIG_HOME/open-audioctl`
/// or `$HOME/.config/open-audioctl`).
#[must_use]
pub fn default_config_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("open-audioctl");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join(".config").join("open-audioctl");
    }
    PathBuf::from(".config/open-audioctl")
}

/// Format the Panasonic SDM `User-Agent` header (`EAH-AZ100 BT_00<4digits>00`).
#[must_use]
pub fn format_sdm_user_agent(fw: Option<&str>) -> String {
    let digits = fw
        .map(str::trim)
        .and_then(|s| {
            let skip = s.chars().count().saturating_sub(5);
            let stripped: String = s.chars().skip(skip).filter(|&c| c != '.').collect();
            (stripped.len() == 4 && stripped.bytes().all(|b| b.is_ascii_digit()))
                .then_some(stripped)
        })
        .unwrap_or_else(|| "0000".to_owned());
    format!("EAH-AZ100 BT_00{digits}00")
}

/// Format the Panasonic SDM `x-ID` header (uppercase MAC without `:` for JP, `"FFFFFFFFFFFF"` otherwise).
#[must_use]
pub fn format_sdm_x_id(address: &str, region: TechnicsRegion) -> String {
    if region != TechnicsRegion::Japan {
        return "FFFFFFFFFFFF".to_owned();
    }
    let cleaned: String = address
        .chars()
        .filter(|&c| c != ':' && c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if cleaned.len() == 12 && cleaned.bytes().all(|b| b.is_ascii_hexdigit()) {
        cleaned
    } else {
        "FFFFFFFFFFFF".to_owned()
    }
}

/// Parse a Technics `EAH-AZ100` version (`"JNZ1ZE 1.040"`, `"SW1.035"`, `"1.040"`, `"10.40"`,
/// or `"00104000"`) into a comparable 4-digit integer (`1035`, `1040`).
///
/// Prefers dotted version tokens over leading alphanumeric model prefixes (such as `"JNZ1ZE"`
/// reported by `0x1C07` on live hardware).
#[must_use]
pub fn parse_technics_version_int(raw: &str) -> Option<u32> {
    let mut last_dot: Option<u32> = None;
    let mut last_plain: Option<u32> = None;
    for token in raw.split_whitespace() {
        let trimmed = token.trim_start_matches(|c: char| !c.is_ascii_digit());
        let Some(core) = trimmed
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .next()
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if core.contains('.') {
            if core.split('.').any(str::is_empty) {
                return None;
            }
            if let Ok(v) = core
                .chars()
                .filter(|&c| c != '.')
                .collect::<String>()
                .parse::<u32>()
            {
                last_dot = Some(v);
            }
        } else if core.len() == 8 && core.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(v) = core[2..6].parse::<u32>() {
                last_plain = Some(v);
            }
        } else if let Ok(v) = core.parse::<u32>() {
            last_plain = Some(v);
        }
    }
    last_dot.or(last_plain)
}

/// Format an SDM raw version (`"00104000"`) into `"1.040"`.
#[must_use]
pub fn format_sdm_version(raw: &str) -> String {
    parse_technics_version_int(raw).map_or_else(
        || raw.trim().to_owned(),
        |v| format!("{}.{:03}", v / 1000, v % 1000),
    )
}

/// Compare two Technics version strings numerically, treating `"JNZ1ZE 1.040"` as equal to `"00104000"`.
#[must_use]
pub fn compare_technics_versions(a: &str, b: &str) -> Ordering {
    match (parse_technics_version_int(a), parse_technics_version_int(b)) {
        (Some(va), Some(vb)) => va.cmp(&vb),
        _ => compare_dotted_fallback(a, b),
    }
}

fn compare_dotted_fallback(a: &str, b: &str) -> Ordering {
    let parse_parts = |s: &str| -> Vec<u32> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<u32>().ok())
            .collect()
    };
    let pa = parse_parts(a);
    let pb = parse_parts(b);
    let max_len = pa.len().max(pb.len());
    for i in 0..max_len {
        let ord = pa
            .get(i)
            .copied()
            .unwrap_or(0)
            .cmp(&pb.get(i).copied().unwrap_or(0));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.trim().cmp(b.trim())
}

/// Build `(User-Agent, x-ID)` headers for a Panasonic SDM firmware request.
#[must_use]
pub fn sdm_headers(address: &str, id: &TechnicsDeviceIdentity) -> (String, String) {
    let primary_fw = match (id.fw_left.as_deref(), id.fw_right.as_deref()) {
        (Some(l), Some(r)) => Some(if compare_technics_versions(l, r) == Ordering::Greater {
            r
        } else {
            l
        }),
        (Some(v), None) | (None, Some(v)) => Some(v),
        (None, None) => None,
    };
    (
        format_sdm_user_agent(primary_fw),
        format_sdm_x_id(address, TechnicsRegion::from_identity(id)),
    )
}

/// Validate that a Panasonic SDM download URL uses HTTPS on `appsdmfdl.svrpf.jp` for `EAH-AZ100`.
///
/// # Errors
///
/// Returns [`FirmwareError::Verification`] if the URL is non-HTTPS, targets another host,
/// or does not reference `EAH-AZ100`.
pub fn validate_sdm_download_url(url: &str) -> Result<(), FirmwareError> {
    let (host, _, _) = parse_https_url(url)
        .map_err(|e| FirmwareError::Verification(format!("invalid SDM download URL: {e}")))?;
    if !host.eq_ignore_ascii_case(SDM_DOWNLOAD_HOST) {
        return Err(FirmwareError::Verification(format!(
            "untrusted SDM download host: {host} (expected {SDM_DOWNLOAD_HOST})"
        )));
    }
    if !url.contains("EAH-AZ100") {
        return Err(FirmwareError::Verification(
            "SDM download URL does not belong to EAH-AZ100".to_owned(),
        ));
    }
    Ok(())
}

fn decode_attr(
    attr: Result<Attribute<'_>, AttrError>,
    decoder: Decoder,
) -> Result<(&[u8], String), FirmwareError> {
    let attr =
        attr.map_err(|e| FirmwareError::Protocol(format!("SDM XML attribute error: {e}")))?;
    let val = attr
        .decode_and_unescape_value(decoder)
        .map_err(|e| FirmwareError::Protocol(format!("SDM XML decode error: {e}")))?
        .into_owned();
    Ok((attr.key.into_inner(), val))
}

/// Parse Panasonic SDM XML response and validate the `<Target name="BT">` release descriptor.
///
/// # Errors
///
/// Returns [`FirmwareError::Protocol`] if the XML is malformed or lacks `<Target name="BT">`,
/// or [`FirmwareError::Verification`] if the URI host/model or hex size attribute is invalid.
pub fn parse_sdm_xml(xml: &str) -> Result<TechnicsSdmRelease, FirmwareError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let decoder = reader.decoder();
    let (mut in_bt, mut in_uri) = (false, false);
    let (mut raw_ver, mut crc, mut size): (Option<String>, Option<String>, Option<u64>) =
        (None, None, None);
    let mut uri_text = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.name().as_ref() == b"Target" => {
                let (mut name, mut ver) = (None, None);
                for attr in e.attributes() {
                    match decode_attr(attr, decoder)? {
                        (b"name", v) => name = Some(v),
                        (b"ver", v) => ver = Some(v),
                        _ => {}
                    }
                }
                in_bt = name.as_deref() == Some("BT");
                if in_bt {
                    raw_ver = ver;
                }
            }
            Ok(Event::Start(e)) if in_bt && e.name().as_ref() == b"URI" => {
                (crc, size) = (None, None);
                uri_text.clear();
                for attr in e.attributes() {
                    let (k, v) = decode_attr(attr, decoder)?;
                    let t = v.trim();
                    if k == b"crc" && !t.is_empty() {
                        crc = Some(t.to_owned());
                    } else if k == b"size" && !t.is_empty() {
                        size = Some(u64::from_str_radix(t, 16).map_err(|_| {
                            FirmwareError::Verification(format!("invalid SDM hex size: {t}"))
                        })?);
                    }
                }
                in_uri = true;
            }
            Ok(Event::Text(e)) if in_uri => {
                let text = e.unescape().map_err(|err| {
                    FirmwareError::Protocol(format!("SDM XML text decode error: {err}"))
                })?;
                uri_text.push_str(&text);
            }
            Ok(Event::CData(e)) if in_uri => {
                uri_text.push_str(&String::from_utf8_lossy(e.as_ref()));
            }
            Ok(Event::End(e)) if in_uri && e.name().as_ref() == b"URI" => {
                let url = uri_text.trim().to_owned();
                validate_sdm_download_url(&url)?;
                let raw_version = raw_ver
                    .take()
                    .map(|v| v.trim().to_owned())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        FirmwareError::Protocol("SDM XML missing Target ver attribute".to_owned())
                    })?;
                let version = format_sdm_version(&raw_version);
                return Ok(TechnicsSdmRelease {
                    raw_version,
                    version,
                    download_url: url,
                    size,
                    crc,
                });
            }
            Ok(Event::End(e)) if e.name().as_ref() == b"Target" => (in_bt, in_uri) = (false, false),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(FirmwareError::Protocol(format!(
                    "Panasonic SDM XML parse error: {err}"
                )));
            }
        }
    }
    Err(FirmwareError::Protocol(
        "Panasonic SDM XML missing Target name=\"BT\" with URI".to_owned(),
    ))
}

/// Load Panasonic SDM credentials and CA path from `config_dir/technics-sdm.json`.
///
/// Missing config blocks only cloud firmware checks while allowing local-file FOTA.
///
/// # Errors
///
/// Returns [`FirmwareError::ConfigMissing`] if the file or required fields/CA cert are missing.
pub fn load_sdm_config_from_dir(config_dir: &Path) -> Result<TechnicsSdmConfig, FirmwareError> {
    let cfg_path = config_dir.join(SDM_CONFIG_FILENAME);
    let raw = std::fs::read_to_string(&cfg_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            FirmwareError::ConfigMissing(
                "Panasonic SDM config missing ($XDG_CONFIG_HOME/open-audioctl/technics-sdm.json)"
                    .to_owned(),
            )
        } else {
            FirmwareError::ConfigMissing(format!("failed to read SDM config: {err}"))
        }
    })?;
    let mut cfg: TechnicsSdmConfig = serde_json::from_str(&raw)
        .map_err(|err| FirmwareError::ConfigMissing(format!("invalid SDM config JSON: {err}")))?;
    trim_in_place(&mut cfg.username);
    trim_in_place(&mut cfg.password);
    if cfg.username.is_empty() || cfg.password.is_empty() {
        return Err(FirmwareError::ConfigMissing(
            "Panasonic SDM config missing username or password".to_owned(),
        ));
    }
    if cfg.ca_cert_path.as_os_str().is_empty() {
        cfg.ca_cert_path = config_dir.join(SDM_DEFAULT_CA_FILENAME);
    } else if let Some(s) = cfg.ca_cert_path.to_str()
        && let Some(rest) = s.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        cfg.ca_cert_path = PathBuf::from(home).join(rest);
    }
    if !cfg.ca_cert_path.is_file() {
        return Err(FirmwareError::ConfigMissing(
            "Panasonic SDM CA certificate missing ($XDG_CONFIG_HOME/open-audioctl/sdmcacert.pem)"
                .to_owned(),
        ));
    }
    let config_proxy = cfg.proxy.take();
    cfg.proxy = resolve_sdm_proxy_with(config_proxy.as_deref(), |k| std::env::var(k).ok());
    Ok(cfg)
}

fn trim_in_place(value: &mut String) {
    let end = value.trim_end().len();
    value.truncate(end);
    let start = value.len() - value.trim_start().len();
    if start > 0 {
        value.drain(..start);
    }
}

fn resolve_sdm_proxy_with(
    config_proxy: Option<&str>,
    mut read_env: impl FnMut(&str) -> Option<String>,
) -> Option<String> {
    config_proxy
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            PROXY_ENV_KEYS.into_iter().find_map(|k| {
                let value = read_env(k)?;
                let trimmed = value.trim();
                // Let the connector reject malformed addresses for a selected scheme.
                let (scheme, _) = trimmed.split_once("://")?;
                ["http", "https", "socks5", "socks5h"]
                    .iter()
                    .any(|supported| scheme.eq_ignore_ascii_case(supported))
                    .then(|| trimmed.to_owned())
            })
        })
}

/// Perform a blocking Panasonic SDM firmware metadata fetch and parse the XML response.
///
/// # Errors
///
/// Returns [`FirmwareError`] on network, TLS, Digest auth, cancellation, or XML parse error.
pub fn fetch_sdm_release_blocking(
    address: &str,
    identity: &TechnicsDeviceIdentity,
    cfg: &TechnicsSdmConfig,
    cancel: &AtomicBool,
) -> Result<TechnicsSdmRelease, FirmwareError> {
    let (user_agent, x_id) = sdm_headers(address, identity);
    let req = SdmGetRequest {
        url: SDM_CHECK_URL,
        allowed_host: SDM_CHECK_HOST,
        ca_cert_path: &cfg.ca_cert_path,
        username: &cfg.username,
        password: &cfg.password,
        user_agent: &user_agent,
        x_id: &x_id,
        proxy: cfg.proxy.as_deref(),
        max_bytes: MAX_SDM_RESPONSE_BYTES,
        expected_size: None,
    };
    let xml_bytes = sdm_https_get_blocking(&req, cancel, |_, _| {})?;
    let xml = String::from_utf8(xml_bytes)
        .map_err(|err| FirmwareError::Protocol(format!("SDM response is not UTF-8: {err}")))?;
    parse_sdm_xml(&xml)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const SAMPLE_SDM_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><PrgRes><Target name=\"BT\" ver=\"00104000\">",
        "<URI no=\"1\" crc=\"2be1eadc\" size=\"00217f20\">",
        "https://appsdmfdl.svrpf.jp/dl/EAH-AZ100/BT_00104000/EAH-AZ100_SW1.040_market_release.bin",
        "</URI></Target></PrgRes>"
    );

    #[test]
    fn formats_sdm_user_agent_and_x_id() {
        assert_eq!(
            format_sdm_user_agent(Some("SW1.035")),
            "EAH-AZ100 BT_00103500"
        );
        assert_eq!(
            format_sdm_user_agent(Some("SW1.040")),
            "EAH-AZ100 BT_00104000"
        );
        assert_eq!(
            format_sdm_user_agent(Some("JNZ1ZE 1.040")),
            "EAH-AZ100 BT_00104000"
        );
        assert_eq!(
            format_sdm_user_agent(Some("10.40")),
            "EAH-AZ100 BT_00104000"
        );
        assert_eq!(format_sdm_user_agent(None), "EAH-AZ100 BT_00000000");
        assert_eq!(format_sdm_user_agent(Some("bad")), "EAH-AZ100 BT_00000000");
        assert_eq!(
            format_sdm_x_id("aa:bb:cc:dd:ee:ff", TechnicsRegion::Japan),
            "AABBCCDDEEFF"
        );
        assert_eq!(
            format_sdm_x_id("aa:bb:cc:dd:ee:ff", TechnicsRegion::Global),
            "FFFFFFFFFFFF"
        );
        assert_eq!(
            format_sdm_x_id("not-a-mac", TechnicsRegion::Japan),
            "FFFFFFFFFFFF"
        );
    }

    #[test]
    fn parses_and_compares_technics_version_integers() {
        assert_eq!(parse_technics_version_int("SW1.035"), Some(1035));
        assert_eq!(parse_technics_version_int("SW1.040"), Some(1040));
        assert_eq!(parse_technics_version_int("JNZ1ZE 1.040"), Some(1040));
        assert_eq!(parse_technics_version_int("JNZ1ZE 1.035"), Some(1035));
        assert_eq!(parse_technics_version_int("1.040"), Some(1040));
        assert_eq!(parse_technics_version_int("10.40"), Some(1040));
        assert_eq!(parse_technics_version_int("00104000"), Some(1040));
        assert_eq!(parse_technics_version_int("invalid"), None);
        assert_eq!(parse_technics_version_int("1..0"), None);
        assert_eq!(
            compare_technics_versions("SW1.035", "00104000"),
            Ordering::Less
        );
        assert_eq!(
            compare_technics_versions("SW1.040", "00104000"),
            Ordering::Equal
        );
        assert_eq!(
            compare_technics_versions("JNZ1ZE 1.040", "00104000"),
            Ordering::Equal
        );
        assert_eq!(
            compare_technics_versions("JNZ1ZE 1.035", "00104000"),
            Ordering::Less
        );
        assert_eq!(
            compare_technics_versions("10.40", "00104000"),
            Ordering::Equal
        );
        assert_eq!(format_sdm_version("00104000"), "1.040");
    }

    #[test]
    fn parses_real_captured_sdm_xml_and_rejects_untrusted_urls() {
        let rel = parse_sdm_xml(SAMPLE_SDM_XML).expect("parsed SDM XML");
        assert_eq!(rel.raw_version, "00104000");
        assert_eq!(rel.version, "1.040");
        assert_eq!(rel.crc.as_deref(), Some("2be1eadc"));
        assert_eq!(rel.size, Some(0x0021_7f20));
        assert_eq!(
            rel.download_url,
            "https://appsdmfdl.svrpf.jp/dl/EAH-AZ100/BT_00104000/EAH-AZ100_SW1.040_market_release.bin"
        );
        for bad_xml in [
            r#"<PrgRes><Target name="BT" ver="00104000"><URI no="1" size="00217f20">https://evil.example.com/dl/EAH-AZ100/fw.bin</URI></Target></PrgRes>"#,
            r#"<PrgRes><Target name="BT" ver="00104000"><URI no="1" size="00217f20">http://appsdmfdl.svrpf.jp/dl/EAH-AZ100/fw.bin</URI></Target></PrgRes>"#,
            r#"<PrgRes><Target name="BT" ver="00104000"><URI no="1" size="00217f20">https://appsdmfdl.svrpf.jp/dl/EAH-AZ80/fw.bin</URI></Target></PrgRes>"#,
        ] {
            assert!(matches!(
                parse_sdm_xml(bad_xml),
                Err(FirmwareError::Verification(_))
            ));
        }
    }

    #[test]
    fn missing_sdm_config_returns_config_missing_and_debug_redacts_password() {
        let dir = Path::new("/nonexistent/open-audioctl-test-sdm-dir");
        assert!(matches!(
            load_sdm_config_from_dir(dir),
            Err(FirmwareError::ConfigMissing(_))
        ));
        let cfg = TechnicsSdmConfig {
            username: "user1".to_owned(),
            password: "very-secret-password".to_owned(),
            ca_cert_path: PathBuf::from("/tmp/ca.pem"),
            proxy: Some("http://u:secret-proxy-pass@127.0.0.1:8080".to_owned()),
        };
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("very-secret-password"));
        assert!(!dbg.contains("secret-proxy-pass"));
    }

    #[test]
    fn honors_https_proxy_from_the_daemon() {
        let selected = resolve_sdm_proxy_with(None, |key| match key {
            "OPEN_AUDIOCTL_PROXY" => Some(" HTTPS://[::1]:8443 ".to_owned()),
            "HTTPS_PROXY" => Some("http://fallback:8080".to_owned()),
            _ => None,
        });
        assert_eq!(selected.as_deref(), Some("HTTPS://[::1]:8443"));
    }

    #[test]
    fn resolves_sdm_proxy_with_config_then_open_audioctl_proxy_precedence() {
        let env_all = |key: &str| match key {
            "OPEN_AUDIOCTL_PROXY" => Some("socks5h://127.0.0.1:1080".to_owned()),
            "HTTPS_PROXY" => Some("http://127.0.0.1:8080".to_owned()),
            "ALL_PROXY" => Some("socks5://127.0.0.1:1081".to_owned()),
            _ => None,
        };
        assert_eq!(
            resolve_sdm_proxy_with(Some(" http://127.0.0.1:9000 "), env_all),
            Some("http://127.0.0.1:9000".to_owned())
        );
        assert_eq!(
            resolve_sdm_proxy_with(None, env_all),
            Some("socks5h://127.0.0.1:1080".to_owned())
        );
        assert_eq!(
            resolve_sdm_proxy_with(Some("   "), env_all),
            Some("socks5h://127.0.0.1:1080".to_owned())
        );

        let env_fallback = |key: &str| match key {
            "OPEN_AUDIOCTL_PROXY" => Some("ftp://127.0.0.1:21".to_owned()),
            "HTTPS_PROXY" => Some("http://127.0.0.1:8080".to_owned()),
            _ => None,
        };
        assert_eq!(
            resolve_sdm_proxy_with(None, env_fallback),
            Some("http://127.0.0.1:8080".to_owned())
        );
    }
}
