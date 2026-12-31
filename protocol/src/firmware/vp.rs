//! Panasonic SDM Voice Guidance (`VG-AZ100`) catalog parser, downloader, and RHO FOTA flasher.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use open_audioctl_airoha::{
    BoxedByteStream, FotaProgressCallback, RaceLink, ReconnectLinkFn, SppRaceLink,
    TwsRhoFotaConfig, run_tws_rho_fota, verify_airoha_fota_image,
};
use open_audioctl_transport::{Clock, RfcommConnector};
use quick_xml::Decoder;
use quick_xml::events::Event;
use quick_xml::events::attributes::{AttrError, Attribute};
use quick_xml::reader::Reader;

use crate::firmware::sdm::{
    SDM_CHECK_HOST, SDM_DOWNLOAD_HOST, TechnicsRegion, TechnicsSdmConfig, format_sdm_x_id,
};
use crate::firmware::sdm_http::{
    MAX_SDM_FIRMWARE_BYTES, MAX_SDM_RESPONSE_BYTES, SdmGetRequest, crc32_hex, parse_https_url,
    sdm_https_get_blocking,
};
use crate::firmware::{
    FirmwareError, MIN_COMMIT_BATTERY_PCT, REBOOT_POLL_INTERVAL, REBOOT_WAIT_TIMEOUT,
    connect_spp_stream, flash_block_reason,
};
use crate::protocol::RaceSession;
use crate::protocol::commands::{TechnicsDeviceIdentity, read_device_identity};

/// Panasonic SDM voice guidance catalog URL for `VG-AZ100`.
pub const SDM_VP_CHECK_URL: &str = "https://appsdmvchk.svrpf.jp/pinfo/VG-AZ100/";

/// Ordered voice guidance language metadata (Russian/English/Japanese first;
/// CJK names always paired with English labels).
pub const VOICE_LANG_META: &[(&str, &str)] = &[
    ("RU", "Русский (RU)"),
    ("EN", "English (EN)"),
    ("JA", "日本語 · Japanese (JA)"),
    ("DE", "Deutsch (DE)"),
    ("FR", "Français (FR)"),
    ("FR-CA", "Français Canada (FR-CA)"),
    ("ES", "Español (ES)"),
    ("IT", "Italiano (IT)"),
    ("PL", "Polski (PL)"),
    ("UK", "Українська (UK)"),
    ("CMN", "中文 · Chinese (CMN)"),
    ("YUE", "廣東話 · Cantonese (YUE)"),
];

/// Parsed voice guidance FOTA package descriptor from Panasonic SDM (`<Target name="VG">`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TechnicsVpPackage {
    /// Uppercase language code (`"RU"`, `"EN"`, `"JA"`, `"CMN"`, `"YUE"`, …).
    pub code: String,
    /// Display label (CJK languages always paired with English).
    pub label: String,
    /// Package version string (e.g. `"00010000"` or `"01.00"`).
    pub version: String,
    /// Validated `https://appsdmfdl.svrpf.jp/...VG-AZ100...` download URL.
    pub download_url: String,
    /// Optional expected payload size in bytes.
    pub size: Option<u64>,
    /// Optional expected lowercase hex IEEE 802.3 CRC-32.
    pub crc: Option<String>,
}

/// Format the Panasonic SDM `User-Agent` header for voice guidance (`VG-AZ100 VG_00<4digits>00`).
#[must_use]
pub fn format_sdm_vp_user_agent(lang_rev: Option<&str>) -> String {
    let digits = lang_rev
        .and_then(|s| {
            let trimmed = s.trim();
            let inner = trimmed
                .split('(')
                .next_back()
                .unwrap_or(trimmed)
                .trim_end_matches(')')
                .trim();
            let skip = inner.chars().count().saturating_sub(5);
            let stripped: String = inner.chars().skip(skip).filter(|&c| c != '.').collect();
            (stripped.len() == 4 && stripped.bytes().all(|b| b.is_ascii_digit()))
                .then_some(stripped)
        })
        .unwrap_or_else(|| "0000".to_owned());
    format!("VG-AZ100 VG_00{digits}00")
}

fn validate_sdm_vp_url(url: &str) -> Result<(), FirmwareError> {
    let (host, _, _) = parse_https_url(url)
        .map_err(|e| FirmwareError::Verification(format!("invalid VP package URL: {e}")))?;
    if !host.eq_ignore_ascii_case(SDM_DOWNLOAD_HOST) {
        return Err(FirmwareError::Verification(format!(
            "untrusted VP download host: {host}"
        )));
    }
    if !url.contains("VG-AZ100") {
        return Err(FirmwareError::Verification(
            "VP download URL does not belong to VG-AZ100".to_owned(),
        ));
    }
    Ok(())
}

fn decode_attr(
    attr: Result<Attribute<'_>, AttrError>,
    decoder: Decoder,
) -> Result<(&[u8], String), FirmwareError> {
    let attr = attr.map_err(|e| FirmwareError::Protocol(format!("VP XML attribute error: {e}")))?;
    let val = attr
        .decode_and_unescape_value(decoder)
        .map_err(|e| FirmwareError::Protocol(format!("VP XML decode error: {e}")))?
        .into_owned();
    Ok((attr.key.into_inner(), val))
}

fn lang_label_and_rank(code: &str) -> (String, usize) {
    VOICE_LANG_META
        .iter()
        .position(|(c, _)| *c == code)
        .map_or_else(
            || (code.to_owned(), usize::MAX),
            |idx| (VOICE_LANG_META[idx].1.to_owned(), idx),
        )
}

/// Parse Panasonic SDM `VG-AZ100` XML into an ordered list of downloadable voice prompt packages
/// (RU, EN, JA first).
///
/// # Errors
///
/// Returns [`FirmwareError::Protocol`] / [`FirmwareError::Verification`] on malformed XML or untrusted URLs.
pub fn parse_sdm_vp_xml(xml: &str) -> Result<Vec<TechnicsVpPackage>, FirmwareError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let decoder = reader.decoder();
    let (mut in_vg, mut in_uri) = (false, false);
    let mut ver_str = String::new();
    let (mut code, mut crc, mut size): (Option<String>, Option<String>, Option<u64>) =
        (None, None, None);
    let mut uri_text = String::new();
    let mut out: Vec<(usize, TechnicsVpPackage)> = Vec::new();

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
                in_vg = name.as_deref() == Some("VG");
                if in_vg {
                    ver_str = ver.unwrap_or_else(|| "01.00".to_owned());
                }
            }
            Ok(Event::Start(e)) if in_vg && e.name().as_ref() == b"URI" => {
                (code, crc, size) = (None, None, None);
                uri_text.clear();
                for attr in e.attributes() {
                    let (k, v) = decode_attr(attr, decoder)?;
                    let t = v.trim();
                    if k == b"no" && !t.is_empty() {
                        code = Some(t.to_ascii_uppercase());
                    } else if k == b"crc" && !t.is_empty() {
                        crc = Some(t.to_owned());
                    } else if k == b"size" && !t.is_empty() {
                        size = Some(u64::from_str_radix(t, 16).map_err(|_| {
                            FirmwareError::Verification(format!("invalid VP hex size: {t}"))
                        })?);
                    }
                }
                in_uri = true;
            }
            Ok(Event::Text(e)) if in_uri => {
                let text = e.unescape().map_err(|err| {
                    FirmwareError::Protocol(format!("VP XML text decode error: {err}"))
                })?;
                uri_text.push_str(&text);
            }
            Ok(Event::CData(e)) if in_uri => {
                uri_text.push_str(&String::from_utf8_lossy(e.as_ref()));
            }
            Ok(Event::End(e)) if in_uri && e.name().as_ref() == b"URI" => {
                in_uri = false;
                let url = uri_text.trim().to_owned();
                if let Some(lang_code) = code.take() {
                    validate_sdm_vp_url(&url)?;
                    let (label, rank) = lang_label_and_rank(&lang_code);
                    out.push((
                        rank,
                        TechnicsVpPackage {
                            code: lang_code,
                            label,
                            version: ver_str.clone(),
                            download_url: url,
                            size,
                            crc: crc.take(),
                        },
                    ));
                }
            }
            Ok(Event::End(e)) if e.name().as_ref() == b"Target" => (in_vg, in_uri) = (false, false),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(FirmwareError::Protocol(format!(
                    "Panasonic VP XML parse error: {err}"
                )));
            }
        }
    }
    out.sort_by_key(|(rank, _)| *rank);
    Ok(out.into_iter().map(|(_, pkg)| pkg).collect())
}

/// Perform a blocking fetch of all available `VG-AZ100` voice guidance packages from Panasonic SDM.
///
/// # Errors
///
/// Returns [`FirmwareError`] on network, TLS, Digest auth, cancellation, or XML parse error.
pub fn fetch_sdm_vp_packages_blocking(
    address: &str,
    identity: &TechnicsDeviceIdentity,
    cfg: &TechnicsSdmConfig,
    cancel: &AtomicBool,
) -> Result<Vec<TechnicsVpPackage>, FirmwareError> {
    let user_agent = format_sdm_vp_user_agent(identity.voice_lang.as_deref());
    let x_id = format_sdm_x_id(address, TechnicsRegion::from_identity(identity));
    let req = SdmGetRequest {
        url: SDM_VP_CHECK_URL,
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
        .map_err(|err| FirmwareError::Protocol(format!("VP SDM response is not UTF-8: {err}")))?;
    parse_sdm_vp_xml(&xml)
}

/// Download and verify a single voice guidance package (`size`, `CRC-32`, Airoha FOTA header/SHA-256).
///
/// # Errors
///
/// Returns [`FirmwareError`] on network error, cancellation, or integrity mismatch.
pub fn download_and_verify_vp_package_blocking<F>(
    address: &str,
    identity: &TechnicsDeviceIdentity,
    cfg: &TechnicsSdmConfig,
    pkg: &TechnicsVpPackage,
    cancel: &AtomicBool,
    on_progress: F,
) -> Result<Vec<u8>, FirmwareError>
where
    F: FnMut(u64, Option<u64>),
{
    validate_sdm_vp_url(&pkg.download_url)?;
    let user_agent = format_sdm_vp_user_agent(identity.voice_lang.as_deref());
    let x_id = format_sdm_x_id(address, TechnicsRegion::from_identity(identity));
    let req = SdmGetRequest {
        url: &pkg.download_url,
        allowed_host: SDM_DOWNLOAD_HOST,
        ca_cert_path: &cfg.ca_cert_path,
        username: &cfg.username,
        password: &cfg.password,
        user_agent: &user_agent,
        x_id: &x_id,
        proxy: cfg.proxy.as_deref(),
        max_bytes: MAX_SDM_FIRMWARE_BYTES,
        expected_size: pkg.size,
    };
    let bytes = sdm_https_get_blocking(&req, cancel, on_progress)?;
    verify_vp_bytes(&bytes, pkg)?;
    Ok(bytes)
}

/// Verify downloaded voice-pack bytes against expected size, CRC-32, and Airoha FOTA container integrity.
///
/// # Errors
///
/// Returns [`FirmwareError::Verification`] on any mismatch or malformed Airoha image.
pub fn verify_vp_bytes(bytes: &[u8], pkg: &TechnicsVpPackage) -> Result<(), FirmwareError> {
    if let Some(expected_size) = pkg.size {
        let actual = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if actual != expected_size {
            return Err(FirmwareError::Verification(format!(
                "voice pack size mismatch: got {actual} B, expected {expected_size} B"
            )));
        }
    }
    if let Some(expected_crc) = pkg.crc.as_deref() {
        let actual_crc = crc32_hex(bytes);
        if !actual_crc.eq_ignore_ascii_case(expected_crc) {
            return Err(FirmwareError::Verification(format!(
                "voice pack CRC-32 mismatch: got {actual_crc}, expected {expected_crc}"
            )));
        }
    }
    let _ = verify_airoha_fota_image(bytes)?;
    Ok(())
}

/// Poll Bluetooth Classic SPP after a voice-pack RHO FOTA commit until the device reconnects
/// and reports `VG_<expected_lang_code>_`.
///
/// # Errors
///
/// Returns [`FirmwareError::Timeout`] if the earbuds do not reconnect before the deadline.
pub async fn wait_for_vp_reboot_and_verify(
    address: &str,
    expected_lang_code: &str,
    connector: &dyn RfcommConnector,
    clock: Arc<dyn Clock>,
) -> Result<TechnicsDeviceIdentity, FirmwareError> {
    let expected_prefix = format!("VG_{expected_lang_code}_");
    let started = clock.now();
    let deadline = started + REBOOT_WAIT_TIMEOUT;
    let mut last_identity: Option<TechnicsDeviceIdentity> = None;
    clock.sleep(REBOOT_POLL_INTERVAL).await;

    loop {
        if let Ok(stream) = connect_spp_stream(address, connector).await {
            let mut session = RaceSession::new(BoxedByteStream(stream), Arc::clone(&clock));
            let post_id = read_device_identity(&mut session).await;
            if post_id
                .voice_lang
                .as_deref()
                .is_some_and(|v| v.contains(&expected_prefix))
            {
                return Ok(post_id);
            }
            last_identity = Some(post_id);
        }
        let now = clock.now();
        if now >= deadline {
            break;
        }
        clock
            .sleep(
                deadline
                    .saturating_duration_since(now)
                    .min(REBOOT_POLL_INTERVAL),
            )
            .await;
    }

    if let Some(id) = last_identity {
        return Ok(id);
    }
    Err(FirmwareError::Timeout(
        "earbuds did not reconnect within 120 s after voice language update".to_owned(),
    ))
}

/// Flash a verified voice guidance Airoha FOTA image (`VG-AZ100`) to both earbuds over Classic
/// Bluetooth SPP using Dual-TWS RHO FOTA, then wait for reboot and verify `0x0025`.
///
/// # Errors
///
/// Returns [`FirmwareError`] on precondition failure, cancellation, transfer error, or reboot timeout.
#[expect(
    clippy::too_many_arguments,
    reason = "injects OS-agnostic connector, clock, cancellation flag, and progress callback cleanly"
)]
pub async fn flash_technics_voice_image(
    address: &str,
    identity: &TechnicsDeviceIdentity,
    lang_code: &str,
    image_bytes: &[u8],
    connector: Arc<dyn RfcommConnector>,
    clock: Arc<dyn Clock>,
    cancel: &AtomicBool,
    on_progress: &mut FotaProgressCallback<'_>,
) -> Result<TechnicsDeviceIdentity, FirmwareError> {
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err(FirmwareError::Cancelled("operation cancelled".to_owned()));
    }
    if let Some(reason) = flash_block_reason(identity) {
        return Err(FirmwareError::Precondition(reason.to_string()));
    }
    let _ = verify_airoha_fota_image(image_bytes)?;

    let stream = connect_spp_stream(address, connector.as_ref()).await?;
    let link: Box<dyn RaceLink> = Box::new(SppRaceLink::from_boxed(stream));
    let fota_cfg = TwsRhoFotaConfig {
        min_transfer_battery_pct: 0,
        min_commit_battery_pct: MIN_COMMIT_BATTERY_PCT,
        pages_per_packet: 2,
    };

    let addr_arc: Arc<str> = Arc::from(address);
    let conn_clone = Arc::clone(&connector);
    let reconnect: ReconnectLinkFn = Box::new(move || {
        let addr = Arc::clone(&addr_arc);
        let conn = Arc::clone(&conn_clone);
        Box::pin(async move {
            let new_stream = connect_spp_stream(&addr, conn.as_ref())
                .await
                .map_err(|e| open_audioctl_airoha::AirohaError::Transport(e.to_string()))?;
            Ok(Box::new(SppRaceLink::from_boxed(new_stream)) as Box<dyn RaceLink>)
        })
    });

    run_tws_rho_fota(
        link,
        clock.as_ref(),
        image_bytes,
        &fota_cfg,
        reconnect,
        cancel,
        on_progress,
    )
    .await?;

    wait_for_vp_reboot_and_verify(address, lang_code, connector.as_ref(), clock).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_VP_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"us-ascii\"?><PrgRes><Group ID=\"1\">",
        "<Target name=\"VG\" ver=\"00010000\">",
        "<URI no=\"JA\" crc=\"d3755a22\" size=\"00072070\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_JA_01.00.bin</URI>",
        "<URI no=\"EN\" crc=\"a88caf53\" size=\"00076dc0\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_EN_01.00.bin</URI>",
        "<URI no=\"RU\" crc=\"960aa08d\" size=\"000825f0\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_RU_01.00.bin</URI>",
        "<URI no=\"CMN\" crc=\"11223344\" size=\"00070000\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_CMN_01.00.bin</URI>",
        "<URI no=\"YUE\" crc=\"55667788\" size=\"00070000\">https://appsdmfdl.svrpf.jp/dl/VG-AZ100/VG_00010000/VoiceGuidance_AZ100_YUE_01.00.bin</URI>",
        "</Target></Group></PrgRes>"
    );

    #[test]
    fn parses_real_captured_vp_xml_and_orders_ru_en_ja_first() {
        assert_eq!(
            format_sdm_vp_user_agent(Some("日本語 · Japanese (VG_JA_01.00)")),
            "VG-AZ100 VG_00010000"
        );
        assert_eq!(
            format_sdm_vp_user_agent(Some("日本語 (VG_JA_01.00)")),
            "VG-AZ100 VG_00010000"
        );
        assert_eq!(format_sdm_vp_user_agent(None), "VG-AZ100 VG_00000000");

        let pkgs = parse_sdm_vp_xml(SAMPLE_VP_XML).expect("parsed");
        assert_eq!(pkgs.len(), 5);
        assert_eq!(pkgs[0].code, "RU");
        assert_eq!(pkgs[0].size, Some(0x0008_25F0));
        assert_eq!(pkgs[0].crc.as_deref(), Some("960aa08d"));
        assert_eq!(pkgs[1].code, "EN");
        assert_eq!(pkgs[2].code, "JA");
        assert!(pkgs[2].label.contains("Japanese"));
        assert_eq!(pkgs[3].code, "CMN");
        assert!(pkgs[3].label.contains("Chinese"));
        assert_eq!(pkgs[4].code, "YUE");
        assert!(pkgs[4].label.contains("Cantonese"));
    }
}
