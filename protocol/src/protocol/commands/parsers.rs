//! Pure payload parsers and string/wire conversion helpers for Technics `EAH-AZ100` RACE commands.

use std::collections::BTreeMap;
use std::str::FromStr;

use crate::protocol::TechnicsError;

use super::ids::CMD_GET_AUTO_PWROFF;
use super::types::{ActiveCodecInfo, OutsideMode, OutsideToggleMask, VoiceAssistant};

const VOICE_LANG_PREFIXES: &[(&str, &str)] = &[
    ("VG_JA_", "日本語 · Japanese"),
    ("VG_EN_", "English"),
    ("VG_DE_", "Deutsch"),
    ("VG_FR-CA_", "Français (CA)"),
    ("VG_FR_", "Français"),
    ("VG_ES_", "Español"),
    ("VG_IT_", "Italiano"),
    ("VG_PL_", "Polski"),
    ("VG_RU_", "Русский"),
    ("VG_UK_", "Українська"),
    ("VG_CMN_", "中文 · Chinese"),
    ("VG_YUE_", "廣東話 · Cantonese"),
];

const VOICE_LANG_CODES: &[(u8, &str)] = &[
    (0, "日本語 · Japanese"),
    (1, "English"),
    (2, "Deutsch"),
    (3, "Français"),
    (4, "Français (CA)"),
    (5, "Español"),
    (6, "Italiano"),
    (7, "Polski"),
    (8, "Русский"),
    (9, "Українська"),
    (10, "中文 · Chinese"),
    (11, "廣東話 · Cantonese"),
];

/// Verify that a RACE command response begins with status `0x00`.
///
/// # Errors
///
/// Returns [`TechnicsError::Protocol`] if the response is empty or has a non-zero status byte.
pub fn check_ok(resp: &[u8], ctx: &str) -> Result<(), TechnicsError> {
    match resp.first().copied() {
        Some(0) => Ok(()),
        Some(code) => Err(TechnicsError::Protocol(format!(
            "{ctx} rejected with status 0x{code:02x}"
        ))),
        None => Err(TechnicsError::Protocol(format!("{ctx} empty response"))),
    }
}

/// Parse the payload of `RACE_CUSTOMER_GET_ALL_DATA` (`0x00F0`) into `cmd_id -> entry_bytes`.
///
/// # Errors
///
/// Returns [`TechnicsError::Protocol`] if the header is truncated or reports a non-zero status.
pub fn parse_get_all_data(payload: &[u8]) -> Result<BTreeMap<u16, Vec<u8>>, TechnicsError> {
    if payload.len() < 2 {
        return Err(TechnicsError::Protocol(
            "GET_ALL_DATA response truncated".to_owned(),
        ));
    }
    if payload[0] != 0 {
        return Err(TechnicsError::Protocol(format!(
            "GET_ALL_DATA returned error status 0x{:02x}",
            payload[0]
        )));
    }
    let count = usize::from(payload[1]);
    let mut pos = 2;
    let mut map = BTreeMap::new();
    for _ in 0..count {
        if pos + 3 > payload.len() {
            break;
        }
        let cmd_id = u16::from_le_bytes([payload[pos], payload[pos + 1]]);
        let entry_len = usize::from(payload[pos + 2]);
        pos += 3;
        if pos + entry_len > payload.len() {
            break;
        }
        if entry_len > 0 {
            map.insert(cmd_id, payload[pos..pos + entry_len].to_vec());
        }
        pos += entry_len;
    }
    Ok(map)
}

/// Parse the 8 user-facing Custom EQ band gains (in integer dB, `-10..=10`) from an Airoha
/// `PeqUiDataStru` `NVKey` (`0xEF00..=0xEF02`) returned by `RACE_READ_NVKEY` (`0x0A00`).
#[must_use]
pub fn parse_peq_ui_bands(nv_payload: &[u8]) -> Option<[i32; 8]> {
    // Skip 2-byte NV length + 5-byte PeqUiDataStru header = 7 bytes.
    const BAND_START: usize = 7;
    const BAND_SIZE: usize = 18;
    const EXPECTED_BANDS: usize = 9;
    if nv_payload.len() < BAND_START + EXPECTED_BANDS * BAND_SIZE {
        return None;
    }
    let mut gains = [0i32; 8];
    // Skip band 0 (20 Hz internal compensation); read user bands 1..9.
    for (out_idx, slot) in gains.iter_mut().enumerate() {
        let base = BAND_START + (out_idx + 1) * BAND_SIZE;
        let raw_gain = i32::from_le_bytes([
            nv_payload[base + 6],
            nv_payload[base + 7],
            nv_payload[base + 8],
            nv_payload[base + 9],
        ]);
        let db = (raw_gain + if raw_gain >= 0 { 50 } else { -50 }) / 100;
        *slot = db.clamp(-10, 10);
    }
    Some(gains)
}

/// Convert an outside-sound wire byte to its stable string key (`"off"`, `"anc"`, `"ambient"`).
#[must_use]
pub const fn mode_byte_to_str(mode: u8) -> &'static str {
    OutsideMode::from_wire(mode).as_str()
}

/// Convert an outside-sound string key to its wire byte.
///
/// # Errors
///
/// Returns [`TechnicsError::InvalidArgs`] if `mode` is unsupported.
pub fn str_to_mode_byte(mode: &str) -> Result<u8, TechnicsError> {
    OutsideMode::from_str(mode).map(OutsideMode::to_wire)
}

/// Convert a touch-cycle bitmask byte to its stable string key.
#[must_use]
pub const fn toggle_mask_to_str(mask: u8) -> &'static str {
    OutsideToggleMask::from_wire(mask).as_str()
}

/// Convert a touch-cycle string key to its wire bitmask byte.
///
/// # Errors
///
/// Returns [`TechnicsError::InvalidArgs`] if `s` is unsupported.
pub fn str_to_toggle_mask(s: &str) -> Result<u8, TechnicsError> {
    OutsideToggleMask::from_str(s).map(OutsideToggleMask::to_wire)
}

/// Convert a voice assistant wire byte to its stable string key.
#[must_use]
pub const fn assistant_byte_to_str(code: u8) -> &'static str {
    VoiceAssistant::from_wire(code).as_str()
}

/// Convert a voice assistant string key to its wire byte.
///
/// # Errors
///
/// Returns [`TechnicsError::InvalidArgs`] if `s` is unsupported.
pub fn str_to_assistant_byte(s: &str) -> Result<u8, TechnicsError> {
    VoiceAssistant::from_str(s).map(VoiceAssistant::to_wire)
}

/// Extract a boolean flag from a `GET_ALL_DATA` response map.
#[must_use]
pub fn data_flag(data: &BTreeMap<u16, Vec<u8>>, cmd: u16) -> bool {
    data.get(&cmd)
        .is_some_and(|b| b.len() >= 2 && b[0] == 0 && b[1] != 0)
}

/// Extract a single byte value from a `GET_ALL_DATA` response map.
#[must_use]
pub fn data_byte(data: &BTreeMap<u16, Vec<u8>>, cmd: u16) -> Option<u8> {
    data.get(&cmd)
        .and_then(|b| (b.len() >= 2 && b[0] == 0).then_some(b[1]))
}

/// Parse `CMD_GET_OUTSIDE_CTRL` (`0x000A`) payload into `(mode, anc_level, ambient_level)`.
#[must_use]
pub fn parse_outside_ctrl(bytes: &[u8]) -> Option<(u8, u8, u8)> {
    if bytes.len() >= 4 && bytes[0] == 0 {
        Some((bytes[1], bytes[2].clamp(1, 100), bytes[3].clamp(1, 100)))
    } else {
        None
    }
}

/// Parse `CMD_GET_AMBIENT_MODE` (`0x0021`) payload into `(ambient_mode_byte, pause_music)`.
#[must_use]
pub fn parse_ambient_mode(bytes: &[u8]) -> (u8, bool) {
    if bytes.len() >= 3 && bytes[0] == 0 {
        (bytes[1], bytes[2] != 0)
    } else {
        (0, false)
    }
}

/// Parse `CMD_GET_CODEC_INFO` (`0x0012`) into a structured [`ActiveCodecInfo`].
#[must_use]
pub fn parse_codec_info(resp: &[u8]) -> ActiveCodecInfo {
    if resp.len() < 2 || resp[0] != 0 {
        return ActiveCodecInfo::Unavailable;
    }
    let name = match resp[1] {
        0 => return ActiveCodecInfo::Idle,
        1 => "SBC",
        2 => "AAC",
        3 => "aptX",
        4 => "aptX LL",
        5 => "aptX HD",
        6 => "LDAC",
        32 => "USB Audio",
        33 => "Analog Audio",
        other => return ActiveCodecInfo::Unknown(other),
    };
    let kbps = if resp.len() >= 7 {
        let bps = u32::from_be_bytes([0, resp[4], resp[5], resp[6]]);
        (8_000..=2_000_000).contains(&bps).then_some(bps / 1000)
    } else {
        None
    };
    ActiveCodecInfo::Known { name, kbps }
}

/// Parse `CMD_GET_AUTO_PWROFF` (`0x0006`) entry into `"off"`, `"5"`, `"10"`, `"30"`, or `"60"`.
#[must_use]
pub fn parse_auto_power_off(data: &BTreeMap<u16, Vec<u8>>) -> &'static str {
    let ao = data
        .get(&CMD_GET_AUTO_PWROFF)
        .and_then(|b| (b.len() >= 3 && b[0] == 0).then_some((b[1], b[2])))
        .unwrap_or((0, 5));
    if ao.0 == 0 {
        return "off";
    }
    match ao.1 {
        5 => "5",
        10 => "10",
        30 => "30",
        60 => "60",
        _ => "off",
    }
}

/// Parse `CMD_GET_CONNECTED_DEVICES` (`0x0049`) into a list of connected host names.
#[must_use]
pub fn parse_connected_devices(resp: &[u8]) -> Vec<String> {
    if resp.len() < 2 || resp[0] != 0 {
        return Vec::new();
    }
    let count = usize::from(resp[1]);
    let mut names = Vec::with_capacity(count);
    for i in 0..count {
        let start = 2 + i * 32;
        if start >= resp.len() {
            break;
        }
        let end = (start + 32).min(resp.len());
        let slice = &resp[start..end];
        let nul = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        let name = String::from_utf8_lossy(&slice[..nul]).trim().to_owned();
        if !name.is_empty() {
            names.push(name);
        }
    }
    names
}

/// Parse `CMD_GET_LANG_REV` (`0x0025`) indication payload into a human-readable voice language label
/// (with English companion names for CJK languages).
#[must_use]
pub fn parse_lang_rev_indication(payload: &[u8]) -> Option<String> {
    if payload.len() < 4 || payload[0] != 0 {
        return None;
    }
    let lang_byte = payload[2];
    let ver_len = usize::from(payload[3]);
    let version = if ver_len > 0 && payload.len() >= 4 + ver_len {
        String::from_utf8_lossy(&payload[4..4 + ver_len])
            .trim_matches('\0')
            .trim()
            .to_owned()
    } else {
        String::new()
    };
    let lang_name = VOICE_LANG_PREFIXES
        .iter()
        .find(|(prefix, _)| version.starts_with(prefix))
        .map(|(_, name)| *name)
        .or_else(|| {
            VOICE_LANG_CODES
                .iter()
                .find(|(code, _)| *code == lang_byte)
                .map(|(_, name)| *name)
        });
    match (lang_name, version.is_empty()) {
        (Some(name), false) => Some(format!("{name} ({version})")),
        (Some(name), true) => Some(name.to_owned()),
        (None, false) => Some(version),
        (None, true) => None,
    }
}

/// Parse `CMD_GET_FW_VERSION` (`0x1C07`) indication payload into a cleaned printable string.
#[must_use]
pub fn parse_fw_version_indication(ind: &[u8]) -> Option<String> {
    if ind.len() < 4 || ind[0] != 0 {
        return None;
    }
    let len = usize::from(ind[2]);
    let end = (3 + len).min(ind.len());
    let cleaned: Vec<u8> = ind[3..end]
        .iter()
        .copied()
        .filter(|&b| b >= 0x20 && b != 0x7F)
        .collect();
    let s = String::from_utf8_lossy(&cleaned).trim().to_owned();
    (!s.is_empty()).then_some(s)
}
