//! Structured readers for overview, noise control, equalizer, and effects on Technics `EAH-AZ100`.

use open_audioctl_transport::ByteStream;

use crate::protocol::commands::{
    AmbientMode, CMD_GET_ADAPTIVE_ANC, CMD_GET_AMBIENT_MODE, CMD_GET_CRADLE_BATTERY,
    CMD_GET_MUSICVIDEO_BUFFER, CMD_GET_NC_ADJUST, CMD_GET_OUTSIDE_CTRL, CMD_GET_OUTSIDE_TOGGLE,
    CMD_GET_SPATIAL_AUDIO, CMD_PEQ_GET_GRP_IDX, CMD_READ_NVKEY, EQ_PRESET_CODES, OutsideMode,
    OutsideToggleMask, TwsBatteryReading, data_byte, parse_ambient_mode, parse_outside_ctrl,
    parse_peq_ui_bands, query_all_data, read_battery_live,
};
use crate::protocol::peq::CustomEqSlot;
use crate::protocol::{RaceSession, TechnicsError};

/// Structured state for overview & `noise` section reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoiseSectionState {
    /// Active outside-sound mode (`Off`, `Anc`, `Ambient`).
    pub mode: OutsideMode,
    /// Manual ANC intensity (`1..=100`).
    pub anc_level: u8,
    /// Ambient passthrough intensity (`1..=100`).
    pub ambient_level: u8,
    /// Adaptive ANC automatic depth adjustment flag.
    pub adaptive_anc: bool,
    /// Ambient passthrough style (`Transparent`, `Attention`).
    pub ambient_mode: AmbientMode,
    /// Pause music while in Attention ambient mode.
    pub ambient_pause_music: bool,
    /// Optional ANC calibration offset in `-12..=8` (units of 0.5 dB).
    pub anc_adjust: Option<i8>,
    /// Optional earbud touch-cycle outside-sound mask.
    pub outside_toggle: Option<OutsideToggleMask>,
    /// Live TWS earbud and charging cradle battery readings.
    pub battery: TwsBatteryReading,
}

/// Structured state for the `eq` section (EQ preset, 8-band curve, spatial audio, latency buffer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqSectionState {
    /// Active EQ preset option key (`"direct"`, `"bass"`, …, `"custom3"`).
    pub preset: &'static str,
    /// Active custom EQ slot when `preset` is `custom1`/`custom2`/`custom3`.
    pub custom_slot: Option<CustomEqSlot>,
    /// 8-band gain values (`-10..=10 dB`) read from `NVKey 0xEF00..=0xEF02` when a custom slot is active.
    pub bands: [i32; 8],
    /// Dolby Atmos spatial audio flag.
    pub spatial_audio: bool,
    /// Dolby head tracking flag.
    pub head_tracking: bool,
    /// Audio buffer mode (`"auto"`, `"music"`, `"video"`).
    pub music_video_buffer: &'static str,
}

impl EqSectionState {
    /// Compute a deterministic revision token that changes whenever the active preset slot or
    /// any of the 8 band gains change.
    #[must_use]
    pub fn curve_revision(&self) -> String {
        let mut out = String::with_capacity(48);
        out.push_str(self.preset);
        out.push(':');
        for (idx, gain) in self.bands.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&gain.to_string());
        }
        out
    }
}

/// Detail level for [`read_noise_state`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseDetail {
    /// Lightweight overview query (mode, levels, ambient mode, adaptive ANC, battery).
    Overview,
    /// Full `noise` section query (also reads `ancAdjust` and `outsideToggle`).
    Full,
}

/// Read overview or full `noise` section state from Technics `EAH-AZ100`.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport or RACE framing error.
pub async fn read_noise_state<S: ByteStream>(
    session: &mut RaceSession<S>,
    detail: NoiseDetail,
) -> Result<NoiseSectionState, TechnicsError> {
    let cmds: &[u16] = match detail {
        NoiseDetail::Full => &[
            CMD_GET_OUTSIDE_CTRL,
            CMD_GET_AMBIENT_MODE,
            CMD_GET_NC_ADJUST,
            CMD_GET_OUTSIDE_TOGGLE,
            CMD_GET_CRADLE_BATTERY,
        ],
        NoiseDetail::Overview => &[
            CMD_GET_OUTSIDE_CTRL,
            CMD_GET_AMBIENT_MODE,
            CMD_GET_CRADLE_BATTERY,
        ],
    };
    let data = query_all_data(session, cmds).await?;
    let (mode_raw, anc_level, ambient_level) = data
        .get(&CMD_GET_OUTSIDE_CTRL)
        .and_then(|b| parse_outside_ctrl(b))
        .unwrap_or((0, 100, 100));
    let (ambient_raw, ambient_pause_music) = data
        .get(&CMD_GET_AMBIENT_MODE)
        .map_or((0, false), |b| parse_ambient_mode(b));
    let adaptive_anc = session
        .exchange_response(CMD_GET_ADAPTIVE_ANC, &[])
        .await
        .is_ok_and(|r| r.len() >= 2 && r[0] == 0 && r[1] != 0);
    let battery = read_battery_live(session, data_byte(&data, CMD_GET_CRADLE_BATTERY)).await;

    let anc_adjust = data_byte(&data, CMD_GET_NC_ADJUST).map(|adj| {
        let clamped = if (20..=40).contains(&adj) { adj } else { 32 };
        i8::try_from(i16::from(clamped) - 32).unwrap_or(0)
    });
    let outside_toggle = data_byte(&data, CMD_GET_OUTSIDE_TOGGLE).map(OutsideToggleMask::from_wire);

    Ok(NoiseSectionState {
        mode: OutsideMode::from_wire(mode_raw),
        anc_level,
        ambient_level,
        adaptive_anc,
        ambient_mode: AmbientMode::from_wire(ambient_raw),
        ambient_pause_music,
        anc_adjust,
        outside_toggle,
        battery,
    })
}

/// Read the `eq` section state (preset, custom curve if active, spatial audio, latency buffer).
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport or RACE framing error.
pub async fn read_eq_state<S: ByteStream>(
    session: &mut RaceSession<S>,
) -> Result<EqSectionState, TechnicsError> {
    let resp = session
        .exchange_response(CMD_PEQ_GET_GRP_IDX, &[0x00, 0x00])
        .await?;
    let preset_byte = if resp.len() >= 4 && resp[2] == 0 {
        resp[3]
    } else {
        0
    };
    let preset = EQ_PRESET_CODES
        .iter()
        .find(|(code, _)| *code == preset_byte)
        .map_or("direct", |(_, key)| *key);
    let custom_slot = CustomEqSlot::from_preset_code(preset_byte);

    let mut bands = [0i32; 8];
    if let Some(slot) = custom_slot {
        let mut req = Vec::with_capacity(4);
        req.extend_from_slice(&slot.ui_nvkey.to_le_bytes());
        req.extend_from_slice(&0x0100u16.to_le_bytes());
        if let Ok(nv_resp) = session.exchange_response(CMD_READ_NVKEY, &req).await
            && let Some(parsed) = parse_peq_ui_bands(&nv_resp)
        {
            bands = parsed;
        }
    }

    let fx = query_all_data(session, &[CMD_GET_SPATIAL_AUDIO, CMD_GET_MUSICVIDEO_BUFFER]).await?;
    let (spatial_audio, head_tracking) = fx
        .get(&CMD_GET_SPATIAL_AUDIO)
        .and_then(|b| (b.len() >= 3 && b[0] == 0).then_some((b[1] != 0, b[2] != 0)))
        .unwrap_or((false, false));
    let music_video_buffer = match data_byte(&fx, CMD_GET_MUSICVIDEO_BUFFER).unwrap_or(0) {
        1 => "music",
        2 => "video",
        _ => "auto",
    };

    Ok(EqSectionState {
        preset,
        custom_slot,
        bands,
        spatial_audio,
        head_tracking,
        music_video_buffer,
    })
}
