//! Voice-prompt connection announcements (`0x0043` / `0x0046`), Find Me target decoding,
//! and structured readers for controls, voice, and device sections on Technics `EAH-AZ100`.

use std::fmt::Write as _;

use open_audioctl_transport::ByteStream;

use crate::protocol::commands::{
    ActiveCodecInfo, CMD_GET_A2DP_OPTION, CMD_GET_ASSISTANT, CMD_GET_AUTO_PWROFF,
    CMD_GET_CODEC_INFO, CMD_GET_COLOR, CMD_GET_CONNECTED_DEVICES, CMD_GET_CRADLE_BATTERY,
    CMD_GET_CRADLE_VERSION, CMD_GET_JUSTMYVOICE, CMD_GET_KEY_ENABLE, CMD_GET_LE_AUDIO,
    CMD_GET_LED_FLASH, CMD_GET_MULTI_POINT, CMD_GET_NOISE_REDUCTION,
    CMD_GET_RINGTONE_WHILE_TALKING, CMD_GET_SAFE_MAX_VOL, CMD_GET_SWITCH_WHILE_PLAYING,
    CMD_GET_VP_SETTINGS, CMD_GET_WEARING_DETECTION3, DeviceColor, TwsBatteryReading,
    VoiceAssistant, data_byte, data_flag, parse_auto_power_off, parse_codec_info,
    parse_connected_devices, query_all_data, read_battery_live, read_fw_version,
    read_voice_language_opt,
};
use crate::protocol::keymap::{EarbudKeymap, SIDE_LEFT, SIDE_RIGHT, read_earbud_keymap};
use crate::protocol::{RaceSession, TechnicsError};

/// Per-device voice-prompt connection announcement record from `CMD_GET_VP_SETTINGS` (`0x0043`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpConnectedDevice {
    /// Uppercase 12-hex MAC address without separators (e.g. `"4C23381B3AF0"`).
    pub mac_hex: String,
    /// Human-readable device name stored in earbud NVRAM.
    pub name: String,
    /// Wire announcement code (`0..=7`).
    pub announce: u8,
}

/// Wire code -> stable option key for per-device connection voice prompts (`0x0043` / `0x0046`).
pub const VP_CONNECTED_MODES: &[(u8, &str)] = &[
    (0, "connected"),
    (1, "tone"),
    (2, "smartphone"),
    (3, "computer"),
    (4, "audio_player"),
    (5, "smartphone2"),
    (6, "tablet"),
    (7, "device"),
];

/// Convert a wire announcement byte to its stable option key.
#[must_use]
pub fn vp_connected_byte_to_str(code: u8) -> &'static str {
    VP_CONNECTED_MODES
        .iter()
        .find(|(b, _)| *b == code)
        .map_or("connected", |(_, k)| *k)
}

/// Convert a per-device VP connection announce key into its wire byte (`0..=7`).
///
/// # Errors
///
/// Returns [`TechnicsError::InvalidArgs`] if `s` is unknown.
pub fn str_to_vp_connected_byte(s: &str) -> Result<u8, TechnicsError> {
    VP_CONNECTED_MODES
        .iter()
        .find(|(_, k)| *k == s)
        .map(|(b, _)| *b)
        .ok_or_else(|| TechnicsError::InvalidArgs(format!("unsupported vpConnected mode: {s}")))
}

/// Parse `CMD_GET_VP_SETTINGS` (`0x0043`) into `(vp_volume, vp_outside_ctrl, paired_devices)`.
#[must_use]
pub fn parse_vp_settings(resp: &[u8]) -> (u8, u8, Vec<VpConnectedDevice>) {
    if resp.len() < 3 || resp[0] != 0 {
        return (8, 1, Vec::new());
    }
    let vp_vol = resp[1].clamp(1, 15);
    let vp_outside = resp[2];
    let mut devices = Vec::new();
    if resp.len() >= 4 {
        let count = usize::from(resp[3]);
        for i in 0..count {
            let start = 4 + i * 39;
            if start + 39 > resp.len() {
                break;
            }
            let rec = &resp[start..start + 39];
            let mut mac_hex = String::with_capacity(12);
            for &b in rec[..6].iter().rev() {
                let _ = write!(mac_hex, "{b:02X}");
            }
            let name_slice = &rec[6..38];
            let nul = name_slice
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(name_slice.len());
            let name = String::from_utf8_lossy(&name_slice[..nul])
                .trim()
                .to_owned();
            let display_name = if name.is_empty() {
                mac_hex.clone()
            } else {
                name
            };
            devices.push(VpConnectedDevice {
                mac_hex,
                name: display_name,
                announce: rec[38],
            });
        }
    }
    (vp_vol, vp_outside, devices)
}

/// Parse `"vpConnected.<12HEX>"` into the 6-byte reversed `BD_ADDR` expected by
/// `CMD_SET_VP_CONNECTED` (`0x0046`).
#[must_use]
pub fn parse_vp_connected_setting_id(id: &str) -> Option<[u8; 6]> {
    let hex = id.strip_prefix("vpConnected.")?;
    if hex.len() != 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut rev = [0u8; 6];
    for (idx, slot) in rev.iter_mut().enumerate() {
        let pos = (5 - idx) * 2;
        *slot = u8::from_str_radix(&hex[pos..pos + 2], 16).ok()?;
    }
    Some(rev)
}

/// Target for `CMD_FIND_ME` (`0x2C01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindMeTarget {
    /// Ring left earbud only.
    Left,
    /// Ring right earbud only.
    Right,
    /// Ring both earbuds.
    Both,
    /// Stop ringing.
    Stop,
}

impl FindMeTarget {
    /// Parse a Find Me option string (`"left"`, `"right"`, `"both"`, `"stop"` or legacy `"off"`).
    ///
    /// # Errors
    ///
    /// Returns [`TechnicsError::InvalidArgs`] on unknown option strings.
    pub fn parse(s: &str) -> Result<Self, TechnicsError> {
        match s {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "both" => Ok(Self::Both),
            "stop" | "off" => Ok(Self::Stop),
            other => Err(TechnicsError::InvalidArgs(format!(
                "unsupported find_me target: {other}"
            ))),
        }
    }
}

/// Structured state for the `controls` section (wearing sensor, touch sensors, LED, keymaps).
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors five independent hardware toggle registers in the controls section"
)]
pub struct ControlsSectionState {
    /// Pause playback when removing an earbud.
    pub wearing_pause: bool,
    /// Resume playback when reinserting an earbud.
    pub wearing_resume: bool,
    /// Accept touch gestures while not worn.
    pub touch_when_off_ear: bool,
    /// Master touch-sensor enable switch.
    pub touch_sensors: bool,
    /// Earbud LED blink indicator enable switch.
    pub led_flash: bool,
    /// Left earbud 12-byte gesture keymap (if connected).
    pub keymap_left: Option<EarbudKeymap>,
    /// Right earbud 12-byte gesture keymap (if connected).
    pub keymap_right: Option<EarbudKeymap>,
}

/// Structured state for the `voice` section (calls, assistant, voice prompts, per-device announcements).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceSectionState {
    /// Voice Focus AI (`JustMyVoice`) enabled flag.
    pub voice_focus_ai: bool,
    /// Call microphone noise reduction (`"normal"` or `"high"`).
    pub call_noise_reduction: &'static str,
    /// Voice assistant selection.
    pub voice_assistant: VoiceAssistant,
    /// Voice prompt volume (`1..=15`).
    pub vp_volume: u8,
    /// Outside control prompt style (`"tone"` or `"voice"`).
    pub vp_outside_ctrl: &'static str,
    /// Installed voice prompt language string (if readable).
    pub voice_lang: Option<String>,
    /// Per-device connection voice prompt overrides.
    pub vp_devices: Vec<VpConnectedDevice>,
}

/// Structured state for the `device` section (power, safety, multipoint, codec, info).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSectionState {
    /// Auto power-off timer key (`"off"`, `"5"`, `"10"`, `"30"`, `"60"`).
    pub auto_power_off: &'static str,
    /// Safe maximum volume percentage (`25..=100`, snapped to step 5 on readback).
    pub safe_max_volume: u8,
    /// Multipoint key (`"off"`, `"two"`, `"three"`).
    pub multipoint: &'static str,
    /// Connection mode key (`"connection"`, `"quality"`, `"ldac"`).
    pub connection_mode: &'static str,
    /// LE Audio (`LC3`) enabled flag.
    pub le_audio: bool,
    /// Multipoint do-not-interrupt playback flag.
    pub switch_while_playing: bool,
    /// Multipoint second-call ringtone flag.
    pub ringtone_while_talking: bool,
    /// Active audio codec and bitrate.
    pub active_codec: ActiveCodecInfo,
    /// Currently connected host device names.
    pub connected_devices: Vec<String>,
    /// Earbud firmware version string.
    pub fw_buds: Option<String>,
    /// Charging cradle firmware version string.
    pub fw_cradle: Option<String>,
    /// Earbud housing color code.
    pub color: DeviceColor,
    /// Live TWS battery reading.
    pub battery: TwsBatteryReading,
}

/// Read the `controls` section state from Technics `EAH-AZ100`.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport or RACE framing error.
pub async fn read_controls_state<S: ByteStream>(
    session: &mut RaceSession<S>,
) -> Result<ControlsSectionState, TechnicsError> {
    let data = query_all_data(
        session,
        &[
            CMD_GET_WEARING_DETECTION3,
            CMD_GET_KEY_ENABLE,
            CMD_GET_LED_FLASH,
        ],
    )
    .await?;
    let (wearing_pause, touch_when_off_ear, wearing_resume) = data
        .get(&CMD_GET_WEARING_DETECTION3)
        .and_then(|b| (b.len() >= 5 && b[0] == 0).then_some((b[2] != 0, b[3] != 0, b[4] != 0)))
        .unwrap_or((true, false, true));
    let keymap_left = read_earbud_keymap(session, SIDE_LEFT).await;
    let keymap_right = read_earbud_keymap(session, SIDE_RIGHT).await;

    Ok(ControlsSectionState {
        wearing_pause,
        wearing_resume,
        touch_when_off_ear,
        touch_sensors: data_flag(&data, CMD_GET_KEY_ENABLE),
        led_flash: data_flag(&data, CMD_GET_LED_FLASH),
        keymap_left,
        keymap_right,
    })
}

/// Read the `voice` section state from Technics `EAH-AZ100`.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport or RACE framing error.
pub async fn read_voice_state<S: ByteStream>(
    session: &mut RaceSession<S>,
) -> Result<VoiceSectionState, TechnicsError> {
    let data = query_all_data(
        session,
        &[
            CMD_GET_JUSTMYVOICE,
            CMD_GET_NOISE_REDUCTION,
            CMD_GET_ASSISTANT,
        ],
    )
    .await?;
    let vp_resp = session
        .exchange_response(CMD_GET_VP_SETTINGS, &[])
        .await
        .ok();
    let (vp_volume, vp_outside_raw, vp_devices) = vp_resp
        .as_deref()
        .map_or((8, 1, Vec::new()), parse_vp_settings);
    let voice_lang = read_voice_language_opt(session).await;

    Ok(VoiceSectionState {
        voice_focus_ai: data_flag(&data, CMD_GET_JUSTMYVOICE),
        call_noise_reduction: if data_flag(&data, CMD_GET_NOISE_REDUCTION) {
            "high"
        } else {
            "normal"
        },
        voice_assistant: VoiceAssistant::from_wire(
            data_byte(&data, CMD_GET_ASSISTANT).unwrap_or(0xFF),
        ),
        vp_volume,
        vp_outside_ctrl: if vp_outside_raw == 0 { "tone" } else { "voice" },
        voice_lang,
        vp_devices,
    })
}

/// Read the `device` section state from Technics `EAH-AZ100`.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport or RACE framing error.
pub async fn read_device_state<S: ByteStream>(
    session: &mut RaceSession<S>,
) -> Result<DeviceSectionState, TechnicsError> {
    let data = query_all_data(
        session,
        &[
            CMD_GET_COLOR,
            CMD_GET_AUTO_PWROFF,
            CMD_GET_A2DP_OPTION,
            CMD_GET_MULTI_POINT,
            CMD_GET_CRADLE_BATTERY,
            CMD_GET_SWITCH_WHILE_PLAYING,
            CMD_GET_RINGTONE_WHILE_TALKING,
            CMD_GET_LE_AUDIO,
            CMD_GET_CRADLE_VERSION,
        ],
    )
    .await?;

    let safe_max_raw = session
        .exchange_response(CMD_GET_SAFE_MAX_VOL, &[])
        .await
        .ok()
        .and_then(|r| (r.len() >= 2 && r[0] == 0).then_some(r[1].clamp(25, 100)))
        .unwrap_or(100);
    // Align hardware readback to step=5 so Range snapshot stays contract-valid.
    let safe_max_volume = (((safe_max_raw - 25) + 2) / 5) * 5 + 25;

    let active_codec = session
        .exchange_response(CMD_GET_CODEC_INFO, &[])
        .await
        .map_or(ActiveCodecInfo::Unavailable, |r| parse_codec_info(&r));
    let connected_devices = session
        .exchange_response(CMD_GET_CONNECTED_DEVICES, &[])
        .await
        .map_or_else(|_| Vec::new(), |r| parse_connected_devices(&r));
    let fw_buds = read_fw_version(session).await;
    let fw_cradle = data.get(&CMD_GET_CRADLE_VERSION).and_then(|b| {
        if b.len() <= 1 || b[0] != 0 {
            return None;
        }
        let cleaned: Vec<u8> = b[1..]
            .iter()
            .copied()
            .filter(|&c| c >= 0x20 && c != 0x7F)
            .collect();
        let s = String::from_utf8_lossy(&cleaned).trim().to_owned();
        (!s.is_empty()).then_some(s)
    });
    let battery = read_battery_live(session, data_byte(&data, CMD_GET_CRADLE_BATTERY)).await;

    Ok(DeviceSectionState {
        auto_power_off: parse_auto_power_off(&data),
        safe_max_volume: safe_max_volume.min(100),
        multipoint: match data_byte(&data, CMD_GET_MULTI_POINT).unwrap_or(0) {
            1 => "two",
            2 => "three",
            _ => "off",
        },
        connection_mode: match data_byte(&data, CMD_GET_A2DP_OPTION).unwrap_or(1) {
            0 | 16 => "connection",
            17 => "ldac",
            _ => "quality",
        },
        le_audio: data_flag(&data, CMD_GET_LE_AUDIO),
        switch_while_playing: data_flag(&data, CMD_GET_SWITCH_WHILE_PLAYING),
        ringtone_while_talking: data_flag(&data, CMD_GET_RINGTONE_WHILE_TALKING),
        active_codec,
        connected_devices,
        fw_buds,
        fw_cradle,
        color: DeviceColor::from_wire(data_byte(&data, CMD_GET_COLOR).unwrap_or(0)),
        battery,
    })
}
