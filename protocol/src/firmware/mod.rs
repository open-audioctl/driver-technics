//! Technics `EAH-AZ100` firmware check, Panasonic SDM download, and Dual-TWS RHO FOTA orchestration.

pub mod sdm;
pub mod sdm_http;
pub mod vp;

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use open_audioctl_airoha::{
    AirohaError, BoxedByteStream, FotaProgressCallback, RaceLink, ReconnectLinkFn, SppRaceLink,
    TwsRhoFotaConfig, run_tws_rho_fota, verify_airoha_fota_image,
};
use open_audioctl_transport::{ByteStream, Clock, RfcommConnector};

use crate::firmware::sdm::{
    SDM_DOWNLOAD_HOST, TechnicsRegion, TechnicsSdmConfig, TechnicsSdmRelease,
    compare_technics_versions, format_sdm_version, sdm_headers, validate_sdm_download_url,
};
use crate::firmware::sdm_http::{
    MAX_SDM_FIRMWARE_BYTES, SdmGetRequest, crc32_hex, sdm_https_get_blocking,
};
use crate::firmware::vp::TechnicsVpPackage;
use crate::models::{AIROHA_SPP_UUID, TECHNICS_RFCOMM_CHANNEL};
use crate::protocol::RaceSession;
use crate::protocol::commands::{TechnicsDeviceIdentity, read_device_identity};

/// Official Japan release notes URL for `EAH-AZ100`.
pub const RELEASE_NOTES_URL_JP: &str = "https://jp.technics.com/support/firmware/EAH-AZ100.html";
/// Official Global release notes URL for `EAH-AZ100`.
pub const RELEASE_NOTES_URL_GLOBAL: &str =
    "https://www.technics.com/support/firmware/EAH-AZ100.html";

/// Minimum battery percentage required on BOTH earbuds before starting transfer (`70%`).
pub const MIN_FLASH_BATTERY_PCT: u8 = 70;
/// Minimum battery percentage required on BOTH earbuds before committing staged FOTA (`40%`).
pub const MIN_COMMIT_BATTERY_PCT: u8 = 40;
/// Maximum time to wait for earbuds to reconnect after a FOTA reboot (`120 s`).
pub const REBOOT_WAIT_TIMEOUT: Duration = Duration::from_mins(2);
/// Poll interval while waiting for post-reboot SPP reconnection (`5 s`).
pub const REBOOT_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Error returned by Technics firmware check, download, or FOTA flashing routines.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FirmwareError {
    /// Invalid arguments or file path.
    InvalidArgs(String),
    /// Local Panasonic SDM credentials or CA certificate missing.
    ConfigMissing(String),
    /// Hardware precondition not satisfied (missing partner earbud, low battery).
    Precondition(String),
    /// Network, TLS, proxy, or HTTP Digest failure.
    Network(String),
    /// Bluetooth RFCOMM/SPP transport failure.
    Transport(String),
    /// Malformed XML or unexpected RACE protocol response.
    Protocol(String),
    /// Integrity check (size, CRC-32, SHA-256, host allowlist, post-reboot version) failed.
    Verification(String),
    /// Device did not reconnect before deadline.
    Timeout(String),
    /// Operation cancelled before commit.
    Cancelled(String),
}

impl fmt::Display for FirmwareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgs(m)
            | Self::ConfigMissing(m)
            | Self::Precondition(m)
            | Self::Network(m)
            | Self::Transport(m)
            | Self::Protocol(m)
            | Self::Verification(m)
            | Self::Timeout(m)
            | Self::Cancelled(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for FirmwareError {}

impl From<AirohaError> for FirmwareError {
    fn from(err: AirohaError) -> Self {
        match err {
            AirohaError::InvalidArgs(m) => Self::InvalidArgs(m),
            AirohaError::Precondition(m) => Self::Precondition(m),
            AirohaError::Verification(m) => Self::Verification(m),
            AirohaError::Transport(m) => Self::Transport(m),
            AirohaError::Protocol(m) => Self::Protocol(m),
            AirohaError::Timeout(m) => Self::Timeout(m),
            AirohaError::Cancelled(m) => Self::Cancelled(m),
            other => Self::Protocol(other.to_string()),
        }
    }
}

/// Earbud side identifier for structured precondition diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarbudSide {
    /// Left earbud.
    Left,
    /// Right earbud.
    Right,
}

/// Reason why flashing is currently blocked by device preconditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashBlockReason {
    /// Partner earbud is disconnected / inside the case.
    PartnerDisconnected,
    /// One earbud is below [`MIN_FLASH_BATTERY_PCT`] (`70%`).
    BatteryTooLow {
        /// Side whose charge is below threshold.
        side: EarbudSide,
        /// Current measured percentage.
        percent: u8,
        /// Required minimum percentage (`70`).
        min_percent: u8,
    },
}

impl fmt::Display for FlashBlockReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PartnerDisconnected => {
                f.write_str("partner earbud disconnected; remove both earbuds from case")
            }
            Self::BatteryTooLow {
                side,
                percent,
                min_percent,
            } => {
                let side_str = match side {
                    EarbudSide::Left => "left",
                    EarbudSide::Right => "right",
                };
                write!(
                    f,
                    "{side_str} earbud battery ({percent}%) is below required {min_percent}%"
                )
            }
        }
    }
}

/// Evaluate whether `identity` satisfies Dual-TWS flashing preconditions (both earbuds connected
/// and each at `>= 70%` battery).
#[must_use]
pub fn flash_block_reason(id: &TechnicsDeviceIdentity) -> Option<FlashBlockReason> {
    if !id.partner_exists {
        return Some(FlashBlockReason::PartnerDisconnected);
    }
    for (pct, side) in [
        (id.battery_left, EarbudSide::Left),
        (id.battery_right, EarbudSide::Right),
    ] {
        if let Some(v) = pct
            && v < MIN_FLASH_BATTERY_PCT
        {
            return Some(FlashBlockReason::BatteryTooLow {
                side,
                percent: v,
                min_percent: MIN_FLASH_BATTERY_PCT,
            });
        }
    }
    None
}

/// Structured firmware update assessment combining device identity and optional SDM metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "flat boolean update-availability flags per earbud side and L/R mismatch state"
)]
pub struct TechnicsUpdateAssessment {
    /// Snapshot of probed earbud/cradle identity.
    pub identity: TechnicsDeviceIdentity,
    /// Optional cloud release descriptor from Panasonic SDM.
    pub release: Option<TechnicsSdmRelease>,
    /// Ordered voice-pack language catalog from Panasonic SDM.
    pub vp_packages: Vec<TechnicsVpPackage>,
    /// Latest formatted version string (`"1.040"`), if known.
    pub latest_display: Option<String>,
    /// Whether either earbud is behind `latest`.
    pub update_available: bool,
    /// Whether the left earbud is behind `latest`.
    pub left_update_available: bool,
    /// Whether the right earbud is behind `latest`.
    pub right_update_available: bool,
    /// True when Agent is already at/above `latest` while Partner lags behind (requires swapping Agent).
    pub partner_behind_agent: bool,
    /// Precondition block reason preventing flashing, if any.
    pub flash_block_reason: Option<FlashBlockReason>,
    /// Official region-specific release notes HTTPS URL.
    pub release_notes_url: &'static str,
}

impl TechnicsUpdateAssessment {
    /// Returns `true` when flashing preconditions are currently met.
    #[must_use]
    pub const fn can_flash(&self) -> bool {
        self.flash_block_reason.is_none()
    }
}

/// Assess update availability, L/R mismatch, preconditions, and regional release notes URL.
#[must_use]
pub fn assess_update(
    identity: TechnicsDeviceIdentity,
    release: Option<TechnicsSdmRelease>,
    fallback_latest: Option<&str>,
    vp_packages: Vec<TechnicsVpPackage>,
) -> TechnicsUpdateAssessment {
    let latest_raw = release
        .as_ref()
        .map(|r| r.raw_version.as_str())
        .or(fallback_latest);
    let latest_display = release
        .as_ref()
        .map(|r| r.version.clone())
        .or_else(|| fallback_latest.map(format_sdm_version));

    let left_update_available = identity
        .fw_left
        .as_deref()
        .zip(latest_raw)
        .is_some_and(|(cur, lat)| compare_technics_versions(cur, lat) == Ordering::Less);
    let right_update_available = identity
        .fw_right
        .as_deref()
        .zip(latest_raw)
        .is_some_and(|(cur, lat)| compare_technics_versions(cur, lat) == Ordering::Less);

    let (agent_fw, partner_fw) = if identity.agent_is_right {
        (identity.fw_right.as_deref(), identity.fw_left.as_deref())
    } else {
        (identity.fw_left.as_deref(), identity.fw_right.as_deref())
    };
    let partner_behind_agent = latest_raw.is_some_and(|lat| {
        agent_fw.is_some_and(|a| compare_technics_versions(a, lat) != Ordering::Less)
            && partner_fw.is_some_and(|p| compare_technics_versions(p, lat) == Ordering::Less)
    });

    let block = flash_block_reason(&identity);
    let release_notes_url = match TechnicsRegion::from_identity(&identity) {
        TechnicsRegion::Japan => RELEASE_NOTES_URL_JP,
        TechnicsRegion::Global => RELEASE_NOTES_URL_GLOBAL,
    };

    TechnicsUpdateAssessment {
        identity,
        release,
        vp_packages,
        latest_display,
        update_available: left_update_available || right_update_available,
        left_update_available,
        right_update_available,
        partner_behind_agent,
        flash_block_reason: block,
        release_notes_url,
    }
}

/// Download a Technics firmware binary from Panasonic SDM (blocking) with progress callbacks.
///
/// # Errors
///
/// Returns [`FirmwareError`] on untrusted URL, cancellation, or HTTPS/Digest error.
pub fn download_sdm_firmware_blocking<F>(
    address: &str,
    identity: &TechnicsDeviceIdentity,
    cfg: &TechnicsSdmConfig,
    release: &TechnicsSdmRelease,
    cancel: &AtomicBool,
    on_progress: F,
) -> Result<Vec<u8>, FirmwareError>
where
    F: FnMut(u64, Option<u64>),
{
    validate_sdm_download_url(&release.download_url)?;
    let (user_agent, x_id) = sdm_headers(address, identity);
    let req = SdmGetRequest {
        url: &release.download_url,
        allowed_host: SDM_DOWNLOAD_HOST,
        ca_cert_path: &cfg.ca_cert_path,
        username: &cfg.username,
        password: &cfg.password,
        user_agent: &user_agent,
        x_id: &x_id,
        proxy: cfg.proxy.as_deref(),
        max_bytes: MAX_SDM_FIRMWARE_BYTES,
        expected_size: release.size,
    };
    sdm_https_get_blocking(&req, cancel, on_progress)
}

/// Verify firmware bytes against optional SDM size/CRC-32 metadata and the Airoha FOTA container.
///
/// # Errors
///
/// Returns [`FirmwareError::Verification`] on size, CRC-32, or Airoha container mismatch.
pub fn verify_firmware_bytes(
    bytes: &[u8],
    release: Option<&TechnicsSdmRelease>,
) -> Result<open_audioctl_airoha::AirohaImageInfo, FirmwareError> {
    if let Some(expected_size) = release.and_then(|r| r.size) {
        let actual_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if actual_size != expected_size {
            return Err(FirmwareError::Verification(format!(
                "firmware size mismatch: got {actual_size} B, expected {expected_size} B"
            )));
        }
    }
    if let Some(expected_crc) = release.and_then(|r| r.crc.as_deref()) {
        let actual_crc = crc32_hex(bytes);
        if !actual_crc.eq_ignore_ascii_case(expected_crc) {
            return Err(FirmwareError::Verification(format!(
                "firmware CRC-32 mismatch: got {actual_crc}, expected {expected_crc}"
            )));
        }
    }
    Ok(verify_airoha_fota_image(bytes)?)
}

pub(crate) async fn connect_spp_stream(
    address: &str,
    connector: &dyn RfcommConnector,
) -> Result<Box<dyn ByteStream>, FirmwareError> {
    let channel = connector
        .resolve_channel(address, AIROHA_SPP_UUID)
        .await
        .unwrap_or(TECHNICS_RFCOMM_CHANNEL);
    connector
        .connect(address, channel)
        .await
        .map_err(|err| FirmwareError::Transport(format!("Bluetooth SPP connect failed: {err}")))
}

/// Poll Bluetooth Classic SPP after a Dual-TWS firmware commit until both earbuds reconnect
/// and report versions `>= expected_version`.
///
/// # Errors
///
/// Returns [`FirmwareError::Verification`] if earbuds reconnect on an older version,
/// or [`FirmwareError::Timeout`] if they fail to reconnect before the deadline.
pub async fn wait_for_reboot_and_verify(
    address: &str,
    expected_version: Option<&str>,
    connector: &dyn RfcommConnector,
    clock: Arc<dyn Clock>,
) -> Result<TechnicsDeviceIdentity, FirmwareError> {
    let started = clock.now();
    let deadline = started + REBOOT_WAIT_TIMEOUT;
    let mut last_identity: Option<TechnicsDeviceIdentity> = None;
    clock.sleep(REBOOT_POLL_INTERVAL).await;

    loop {
        if let Ok(stream) = connect_spp_stream(address, connector).await {
            let mut session = RaceSession::new(BoxedByteStream(stream), Arc::clone(&clock));
            let post_id = read_device_identity(&mut session).await;
            if let Some((l, r)) = post_id.fw_left.as_deref().zip(post_id.fw_right.as_deref())
                && expected_version.is_none_or(|t| {
                    compare_technics_versions(l, t) != Ordering::Less
                        && compare_technics_versions(r, t) != Ordering::Less
                })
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

    if let Some(id) = last_identity
        && let Some(target) = expected_version
    {
        return Err(FirmwareError::Verification(format!(
            "firmware version after reboot did not reach {} (L: {}, R: {})",
            format_sdm_version(target),
            id.fw_left.as_deref().unwrap_or("-"),
            id.fw_right.as_deref().unwrap_or("-"),
        )));
    }
    Err(FirmwareError::Timeout(
        "earbuds did not reconnect within 120 s after firmware reboot".to_owned(),
    ))
}

/// Flash a verified Technics `EAH-AZ100` Dual-TWS firmware image over Classic Bluetooth SPP via
/// Airoha RHO FOTA (`open_audioctl_airoha::run_tws_rho_fota`), then wait for reboot and verify
/// `0x1C07` on both earbuds.
///
/// # Errors
///
/// Returns [`FirmwareError`] on precondition failure, verification failure, cancellation,
/// FOTA transfer error, or post-reboot version mismatch/timeout.
#[expect(
    clippy::too_many_arguments,
    reason = "injects OS-agnostic connector, clock, cancellation flag, and progress callback cleanly"
)]
pub async fn flash_technics_firmware_image(
    address: &str,
    identity: &TechnicsDeviceIdentity,
    release: Option<&TechnicsSdmRelease>,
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
    let image_info = verify_firmware_bytes(image_bytes, release)?;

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
                .map_err(|e| AirohaError::Transport(e.to_string()))?;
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

    let expected_version = release
        .map(|r| r.raw_version.as_str())
        .or(image_info.sdk_version.as_deref());
    wait_for_reboot_and_verify(address, expected_version, connector.as_ref(), clock).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firmware::sdm::parse_sdm_xml;

    const SAMPLE_SDM_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><PrgRes><Target name=\"BT\" ver=\"00104000\">",
        "<URI no=\"1\" crc=\"2be1eadc\" size=\"00217f20\">",
        "https://appsdmfdl.svrpf.jp/dl/EAH-AZ100/BT_00104000/EAH-AZ100_SW1.040_market_release.bin",
        "</URI></Target></PrgRes>"
    );

    #[test]
    fn assesses_update_with_lr_mismatch_low_battery_and_region_release_notes() {
        let release = parse_sdm_xml(SAMPLE_SDM_XML).expect("release");
        let jp_mismatch = TechnicsDeviceIdentity {
            model_id: Some(0x00A0),
            agent_is_right: true,
            partner_exists: true,
            fw_left: Some("SW1.035".to_owned()),
            fw_right: Some("SW1.040".to_owned()),
            cradle_fw: Some("CS1.012".to_owned()),
            voice_lang: Some("日本語 · Japanese (VG_JA_01.00)".to_owned()),
            battery_left: Some(80),
            battery_right: Some(85),
        };
        let info = assess_update(jp_mismatch, Some(release.clone()), None, Vec::new());
        assert!(info.update_available);
        assert!(info.can_flash());
        assert!(info.partner_behind_agent);
        assert!(info.left_update_available);
        assert!(!info.right_update_available);
        assert_eq!(info.release_notes_url, RELEASE_NOTES_URL_JP);

        // JNZ1ZE 1.040 is treated as up-to-date against 00104000 (1.040); 60% blocks flashing.
        let global_low_bat = TechnicsDeviceIdentity {
            model_id: Some(0x00A1),
            agent_is_right: false,
            partner_exists: true,
            fw_left: Some("JNZ1ZE 1.040".to_owned()),
            fw_right: Some("JNZ1ZE 1.040".to_owned()),
            cradle_fw: None,
            voice_lang: None,
            battery_left: Some(60),
            battery_right: Some(90),
        };
        let info2 = assess_update(global_low_bat, Some(release), None, Vec::new());
        assert!(!info2.update_available);
        assert!(!info2.can_flash());
        assert_eq!(
            info2.flash_block_reason,
            Some(FlashBlockReason::BatteryTooLow {
                side: EarbudSide::Left,
                percent: 60,
                min_percent: 70,
            })
        );
        assert_eq!(info2.release_notes_url, RELEASE_NOTES_URL_GLOBAL);
    }

    #[test]
    fn blocks_flashing_when_partner_disconnected() {
        let single_bud = TechnicsDeviceIdentity {
            model_id: Some(0x00A1),
            agent_is_right: false,
            partner_exists: false,
            fw_left: Some("SW1.035".to_owned()),
            fw_right: None,
            cradle_fw: None,
            voice_lang: None,
            battery_left: Some(95),
            battery_right: None,
        };
        assert_eq!(
            flash_block_reason(&single_bud),
            Some(FlashBlockReason::PartnerDisconnected)
        );
    }
}
