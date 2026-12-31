//! Typed RACE command writers for Technics `EAH-AZ100`.

use std::str::FromStr;

use open_audioctl_transport::ByteStream;

use crate::protocol::commands::{
    AmbientMode, CMD_CHECK_AGENT_CHANNEL, CMD_FIND_ME, CMD_FIX_OUTSIDECTRL, CMD_FIX_VP_SETTINGS,
    CMD_GET_AMBIENT_MODE, CMD_GET_OUTSIDE_CTRL, CMD_GET_SPATIAL_AUDIO, CMD_GET_WEARING_DETECTION3,
    CMD_PEQ_SET_GRP_IDX, CMD_SET_A2DP_OPTION, CMD_SET_ADAPTIVE_ANC, CMD_SET_AMBIENT_MODE,
    CMD_SET_ASSISTANT, CMD_SET_AUTO_PWROFF, CMD_SET_JUSTMYVOICE, CMD_SET_KEY_ENABLE,
    CMD_SET_LE_AUDIO, CMD_SET_LED_FLASH, CMD_SET_MULTI_POINT, CMD_SET_MUSICVIDEO_BUFFER,
    CMD_SET_NC_ADJUST, CMD_SET_NOISE_REDUCTION, CMD_SET_OUTSIDE_CTRL, CMD_SET_OUTSIDE_TOGGLE,
    CMD_SET_RINGTONE_WHILE_TALKING, CMD_SET_SAFE_MAX_VOL, CMD_SET_SPATIAL_AUDIO,
    CMD_SET_SWITCH_WHILE_PLAYING, CMD_SET_VP_CONNECTED, CMD_SET_VP_OUTSIDE_CTRL, CMD_SET_VP_VOLUME,
    CMD_SET_WEARING_DETECTION3, EQ_PRESET_CODES, OutsideMode, OutsideToggleMask, VoiceAssistant,
    check_ok, parse_ambient_mode, parse_outside_ctrl,
};
use crate::protocol::keymap::{
    ResetKeymapTarget, find_gesture_spec, write_gesture_setting, write_reset_keymap,
};
use crate::protocol::other::{
    FindMeTarget, parse_vp_connected_setting_id, str_to_vp_connected_byte,
};
use crate::protocol::peq::apply_and_save_custom_eq;
use crate::protocol::{RaceSession, TechnicsError};

async fn exchange_ok<S: ByteStream>(
    session: &mut RaceSession<S>,
    cmd: u16,
    payload: &[u8],
    ctx: &str,
) -> Result<(), TechnicsError> {
    let r = session.exchange_response(cmd, payload).await?;
    check_ok(&r, ctx)
}

/// Write `mode`, `ancLevel`, or `ambientLevel` preserving sibling fields and committing via
/// `CMD_FIX_OUTSIDECTRL` (`0x0030`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid values or device rejection.
pub async fn write_outside_ctrl_mode<S: ByteStream>(
    session: &mut RaceSession<S>,
    mode: OutsideMode,
) -> Result<(), TechnicsError> {
    let cur = session.exchange_response(CMD_GET_OUTSIDE_CTRL, &[]).await?;
    let (_, anc, amb) = parse_outside_ctrl(&cur).ok_or_else(|| {
        TechnicsError::Protocol("failed reading current outside control state".to_owned())
    })?;
    exchange_ok(
        session,
        CMD_SET_OUTSIDE_CTRL,
        &[mode.to_wire(), anc, amb],
        "SET_OUTSIDE_CTRL",
    )
    .await?;
    exchange_ok(session, CMD_FIX_OUTSIDECTRL, &[], "FIX_OUTSIDECTRL").await
}

/// Write manual ANC level (`1..=100`) preserving current mode and ambient level.
///
/// # Errors
///
/// Returns [`TechnicsError`] if `level` is outside `1..=100` or hardware rejects the command.
pub async fn write_anc_level<S: ByteStream>(
    session: &mut RaceSession<S>,
    level: u8,
) -> Result<(), TechnicsError> {
    if !(1..=100).contains(&level) {
        return Err(TechnicsError::InvalidArgs(format!(
            "ancLevel out of range 1..=100: {level}"
        )));
    }
    let cur = session.exchange_response(CMD_GET_OUTSIDE_CTRL, &[]).await?;
    let (mode, _, amb) = parse_outside_ctrl(&cur).ok_or_else(|| {
        TechnicsError::Protocol("failed reading current outside control state".to_owned())
    })?;
    exchange_ok(
        session,
        CMD_SET_OUTSIDE_CTRL,
        &[mode, level, amb],
        "SET_OUTSIDE_CTRL",
    )
    .await?;
    exchange_ok(session, CMD_FIX_OUTSIDECTRL, &[], "FIX_OUTSIDECTRL").await
}

/// Write ambient passthrough level (`1..=100`) preserving current mode and ANC level.
///
/// # Errors
///
/// Returns [`TechnicsError`] if `level` is outside `1..=100` or hardware rejects the command.
pub async fn write_ambient_level<S: ByteStream>(
    session: &mut RaceSession<S>,
    level: u8,
) -> Result<(), TechnicsError> {
    if !(1..=100).contains(&level) {
        return Err(TechnicsError::InvalidArgs(format!(
            "ambientLevel out of range 1..=100: {level}"
        )));
    }
    let cur = session.exchange_response(CMD_GET_OUTSIDE_CTRL, &[]).await?;
    let (mode, anc, _) = parse_outside_ctrl(&cur).ok_or_else(|| {
        TechnicsError::Protocol("failed reading current outside control state".to_owned())
    })?;
    exchange_ok(
        session,
        CMD_SET_OUTSIDE_CTRL,
        &[mode, anc, level],
        "SET_OUTSIDE_CTRL",
    )
    .await?;
    exchange_ok(session, CMD_FIX_OUTSIDECTRL, &[], "FIX_OUTSIDECTRL").await
}

/// Toggle Adaptive ANC (`CMD_SET_ADAPTIVE_ANC = 0x0068`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport failure or rejection.
pub async fn write_adaptive_anc<S: ByteStream>(
    session: &mut RaceSession<S>,
    enabled: bool,
) -> Result<(), TechnicsError> {
    exchange_ok(
        session,
        CMD_SET_ADAPTIVE_ANC,
        &[u8::from(enabled)],
        "SET_ADAPTIVE_ANC",
    )
    .await
}

/// Write ambient mode (`transparent` / `attention`) while preserving `ambientPauseMusic`.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport failure or rejection.
pub async fn write_ambient_mode<S: ByteStream>(
    session: &mut RaceSession<S>,
    mode: AmbientMode,
) -> Result<(), TechnicsError> {
    let cur = session.exchange_response(CMD_GET_AMBIENT_MODE, &[]).await?;
    let (_, pause) = parse_ambient_mode(&cur);
    exchange_ok(
        session,
        CMD_SET_AMBIENT_MODE,
        &[mode.to_wire(), u8::from(pause)],
        "SET_AMBIENT_MODE",
    )
    .await
}

/// Write `ambientPauseMusic` while preserving current ambient mode.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport failure or rejection.
pub async fn write_ambient_pause_music<S: ByteStream>(
    session: &mut RaceSession<S>,
    pause: bool,
) -> Result<(), TechnicsError> {
    let cur = session.exchange_response(CMD_GET_AMBIENT_MODE, &[]).await?;
    let (am, _) = parse_ambient_mode(&cur);
    exchange_ok(
        session,
        CMD_SET_AMBIENT_MODE,
        &[am, u8::from(pause)],
        "SET_AMBIENT_MODE",
    )
    .await
}

/// Write ANC pre-adjustment calibration (`-12..=8`, units of 0.5 dB).
///
/// # Errors
///
/// Returns [`TechnicsError`] if `delta` is outside `-12..=8` or hardware rejects the command.
pub async fn write_anc_adjust<S: ByteStream>(
    session: &mut RaceSession<S>,
    delta: i64,
) -> Result<(), TechnicsError> {
    if !(-12..=8).contains(&delta) {
        return Err(TechnicsError::InvalidArgs(format!(
            "ancAdjust out of range -12..=8: {delta}"
        )));
    }
    let raw = u8::try_from(delta + 32)
        .map_err(|_| TechnicsError::InvalidArgs("ancAdjust conversion failed".to_owned()))?;
    exchange_ok(session, CMD_SET_NC_ADJUST, &[raw, 0x02], "SET_NC_ADJUST").await
}

/// Write earbud outside-sound touch-cycle bitmask (`CMD_SET_OUTSIDE_TOGGLE = 0x0016`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport failure or rejection.
pub async fn write_outside_toggle<S: ByteStream>(
    session: &mut RaceSession<S>,
    mask: OutsideToggleMask,
) -> Result<(), TechnicsError> {
    exchange_ok(
        session,
        CMD_SET_OUTSIDE_TOGGLE,
        &[mask.to_wire()],
        "SET_OUTSIDE_TOGGLE",
    )
    .await
}

/// Write EQ preset (`CMD_PEQ_SET_GRP_IDX = 0x0900`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on unknown preset key or rejection.
pub async fn write_eq_preset<S: ByteStream>(
    session: &mut RaceSession<S>,
    key: &str,
) -> Result<(), TechnicsError> {
    let code = EQ_PRESET_CODES
        .iter()
        .find(|(_, k)| *k == key)
        .map(|(c, _)| *c)
        .ok_or_else(|| TechnicsError::InvalidArgs(format!("unsupported eqPreset: {key}")))?;
    let r = session
        .exchange_response(CMD_PEQ_SET_GRP_IDX, &[0x00, 0x00, code])
        .await?;
    if r.get(2).copied() != Some(0) {
        return Err(TechnicsError::Protocol(format!(
            "SET_PEQ_GRP_IDX failed: {r:02x?}"
        )));
    }
    Ok(())
}

/// Write 8-band Custom EQ curve (`-10..=10 dB`) to Agent and AWS Partner.
///
/// # Errors
///
/// Returns [`TechnicsError`] if slot is non-custom, gains are out of range, or hardware rejects.
pub async fn write_eq_curve<S: ByteStream>(
    session: &mut RaceSession<S>,
    slot: Option<&str>,
    gains_db: &[i32; 8],
) -> Result<(), TechnicsError> {
    apply_and_save_custom_eq(session, slot, gains_db).await
}

/// Write Dolby spatial audio or head tracking toggle (`CMD_SET_SPATIAL_AUDIO = 0x0064`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport failure or rejection.
pub async fn write_spatial_setting<S: ByteStream>(
    session: &mut RaceSession<S>,
    field: &str,
    enabled: bool,
) -> Result<(), TechnicsError> {
    let cur = session
        .exchange_response(CMD_GET_SPATIAL_AUDIO, &[])
        .await?;
    let (mut sp, mut ht) = if cur.len() >= 3 && cur[0] == 0 {
        (cur[1] != 0, cur[2] != 0)
    } else {
        (false, false)
    };
    match field {
        "spatialAudio" => {
            sp = enabled;
            if !sp {
                ht = false;
            }
        }
        "headTracking" => {
            ht = enabled;
            if ht {
                sp = true;
            }
        }
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported spatial setting: {other}"
            )));
        }
    }
    exchange_ok(
        session,
        CMD_SET_SPATIAL_AUDIO,
        &[u8::from(sp), u8::from(ht)],
        "SET_SPATIAL_AUDIO",
    )
    .await
}

/// Write audio latency/buffer mode (`"auto"`, `"music"`, `"video"`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid value or rejection.
pub async fn write_music_video_buffer<S: ByteStream>(
    session: &mut RaceSession<S>,
    mode: &str,
) -> Result<(), TechnicsError> {
    let b = match mode {
        "auto" => 0,
        "music" => 1,
        "video" => 2,
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported musicVideoBuffer: {other}"
            )));
        }
    };
    exchange_ok(
        session,
        CMD_SET_MUSICVIDEO_BUFFER,
        &[b],
        "SET_MUSICVIDEO_BUFFER",
    )
    .await
}

/// Write one wearing-detection boolean field (`wearingPause`, `wearingResume`, `touchWhenOffEar`),
/// always keeping `EAH-AZ100` `ALWAYS_ON` byte 0 = `1` and preserving sibling flags.
///
/// # Errors
///
/// Returns [`TechnicsError`] on unknown field, read failure, or rejection.
pub async fn write_wearing_field<S: ByteStream>(
    session: &mut RaceSession<S>,
    field: &str,
    enabled: bool,
) -> Result<(), TechnicsError> {
    let cur = session
        .exchange_response(CMD_GET_WEARING_DETECTION3, &[])
        .await?;
    if cur.len() < 5 || cur[0] != 0 {
        return Err(TechnicsError::Protocol(
            "failed reading wearing detection state".to_owned(),
        ));
    }
    let mut b = [1, cur[2], cur[3], cur[4]];
    let flag = u8::from(enabled);
    match field {
        "wearingPause" => b[1] = flag,
        "touchWhenOffEar" => b[2] = flag,
        "wearingResume" => b[3] = flag,
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported wearing setting: {other}"
            )));
        }
    }
    exchange_ok(
        session,
        CMD_SET_WEARING_DETECTION3,
        &b,
        "SET_WEARING_DETECTION3",
    )
    .await
}

/// Write Voice Focus AI (`JustMyVoice`) toggle (`CMD_SET_JUSTMYVOICE = 0x002D`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport failure or rejection.
pub async fn write_voice_focus_ai<S: ByteStream>(
    session: &mut RaceSession<S>,
    enabled: bool,
) -> Result<(), TechnicsError> {
    exchange_ok(
        session,
        CMD_SET_JUSTMYVOICE,
        &[u8::from(enabled)],
        "SET_JUSTMYVOICE",
    )
    .await
}

/// Write call microphone noise reduction (`"normal"` or `"high"`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid value or rejection.
pub async fn write_call_noise_reduction<S: ByteStream>(
    session: &mut RaceSession<S>,
    mode: &str,
) -> Result<(), TechnicsError> {
    let b = match mode {
        "normal" => 0,
        "high" => 1,
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported callNoiseReduction: {other}"
            )));
        }
    };
    exchange_ok(
        session,
        CMD_SET_NOISE_REDUCTION,
        &[b],
        "SET_NOISE_REDUCTION",
    )
    .await
}

/// Write Find Me tone/LED target (`left`, `right`, `both`, `stop`) resolving Agent/Partner side.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport failure or rejection.
pub async fn write_find_me<S: ByteStream>(
    session: &mut RaceSession<S>,
    target: FindMeTarget,
) -> Result<(), TechnicsError> {
    let payload: [u8; 3] = match target {
        FindMeTarget::Stop => [0, 0, 2],
        FindMeTarget::Both => [1, 1, 2],
        FindMeTarget::Left | FindMeTarget::Right => {
            let agent_is_right = session
                .exchange_response(CMD_CHECK_AGENT_CHANNEL, &[])
                .await
                .ok()
                .and_then(|r| (r.len() >= 2 && r[0] == 0).then_some(r[1] == 1))
                .unwrap_or(false);
            let want_right = target == FindMeTarget::Right;
            let role = u8::from(want_right != agent_is_right); // 0 = agent, 1 = partner
            [1, 1, role]
        }
    };
    exchange_ok(session, CMD_FIND_ME, &payload, "FIND_ME").await
}

/// Write per-device connection voice prompt announcement (`0x0046` + `0x0048`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on unknown mode or rejection.
pub async fn write_vp_connected<S: ByteStream>(
    session: &mut RaceSession<S>,
    mac_le: [u8; 6],
    mode_key: &str,
) -> Result<(), TechnicsError> {
    let code = str_to_vp_connected_byte(mode_key)?;
    let mut payload = [0u8; 7];
    payload[..6].copy_from_slice(&mac_le);
    payload[6] = code;
    exchange_ok(session, CMD_SET_VP_CONNECTED, &payload, "SET_VP_CONNECTED").await?;
    exchange_ok(session, CMD_FIX_VP_SETTINGS, &[], "FIX_VP_SETTINGS").await
}

/// Write a single boolean flag (`leAudio`, `switchWhilePlaying`, `ringtoneWhileTalking`,
/// `touchSensors`, `ledFlash`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on unknown setting ID or rejection.
pub async fn write_simple_toggle<S: ByteStream>(
    session: &mut RaceSession<S>,
    id: &str,
    enabled: bool,
) -> Result<(), TechnicsError> {
    let cmd = match id {
        "leAudio" => CMD_SET_LE_AUDIO,
        "switchWhilePlaying" => CMD_SET_SWITCH_WHILE_PLAYING,
        "ringtoneWhileTalking" => CMD_SET_RINGTONE_WHILE_TALKING,
        "ledFlash" => CMD_SET_LED_FLASH,
        "touchSensors" => CMD_SET_KEY_ENABLE,
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported technics toggle: {other}"
            )));
        }
    };
    exchange_ok(session, cmd, &[u8::from(enabled)], id).await
}

/// Write auto power-off timer (`"off"`, `"5"`, `"10"`, `"30"`, `"60"`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid value or rejection.
pub async fn write_auto_power_off<S: ByteStream>(
    session: &mut RaceSession<S>,
    val: &str,
) -> Result<(), TechnicsError> {
    let (mode, mins) = match val {
        "off" => (0u8, 5u8),
        "5" => (1, 5),
        "10" => (1, 10),
        "30" => (1, 30),
        "60" => (1, 60),
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported autoPowerOff: {other}"
            )));
        }
    };
    exchange_ok(
        session,
        CMD_SET_AUTO_PWROFF,
        &[mode, mins],
        "SET_AUTO_PWROFF",
    )
    .await
}

/// Write safe maximum volume cap (`25..=100`).
///
/// # Errors
///
/// Returns [`TechnicsError`] if out of range or rejected.
pub async fn write_safe_max_volume<S: ByteStream>(
    session: &mut RaceSession<S>,
    vol: u8,
) -> Result<(), TechnicsError> {
    if !(25..=100).contains(&vol) {
        return Err(TechnicsError::InvalidArgs(format!(
            "safeMaxVolume out of range 25..=100: {vol}"
        )));
    }
    exchange_ok(session, CMD_SET_SAFE_MAX_VOL, &[vol], "SET_SAFE_MAX_VOL").await
}

/// Write Multipoint mode (`"off"`, `"two"`, `"three"`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid value or rejection.
pub async fn write_multipoint<S: ByteStream>(
    session: &mut RaceSession<S>,
    val: &str,
) -> Result<(), TechnicsError> {
    let b = match val {
        "off" => 0,
        "two" => 1,
        "three" => 2,
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported multipoint: {other}"
            )));
        }
    };
    exchange_ok(session, CMD_SET_MULTI_POINT, &[b], "SET_MULTI_POINT").await
}

/// Write Bluetooth connection/codec priority (`"connection"`, `"quality"`, `"ldac"`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid value or rejection.
pub async fn write_connection_mode<S: ByteStream>(
    session: &mut RaceSession<S>,
    val: &str,
) -> Result<(), TechnicsError> {
    let b = match val {
        "connection" => 0,
        "quality" => 1,
        "ldac" => 17,
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported connectionMode: {other}"
            )));
        }
    };
    exchange_ok(session, CMD_SET_A2DP_OPTION, &[b], "SET_A2DP_OPTION").await
}

/// Write voice assistant selection (`"off"`, `"device"`, `"alexa"`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid value or rejection.
pub async fn write_voice_assistant<S: ByteStream>(
    session: &mut RaceSession<S>,
    val: &str,
) -> Result<(), TechnicsError> {
    let assistant = VoiceAssistant::from_str(val)?;
    exchange_ok(
        session,
        CMD_SET_ASSISTANT,
        &[assistant.to_wire()],
        "SET_ASSISTANT",
    )
    .await
}

/// Write voice prompt volume (`1..=15`) and commit with `CMD_FIX_VP_SETTINGS` (`0x0048`).
///
/// # Errors
///
/// Returns [`TechnicsError`] if out of range or rejected.
pub async fn write_vp_volume<S: ByteStream>(
    session: &mut RaceSession<S>,
    vol: u8,
) -> Result<(), TechnicsError> {
    if !(1..=15).contains(&vol) {
        return Err(TechnicsError::InvalidArgs(format!(
            "vpVolume out of range 1..=15: {vol}"
        )));
    }
    exchange_ok(session, CMD_SET_VP_VOLUME, &[vol], "SET_VP_VOLUME").await?;
    exchange_ok(session, CMD_FIX_VP_SETTINGS, &[], "FIX_VP_SETTINGS").await
}

/// Write outside-control voice prompt mode (`"tone"`, `"voice"`) and commit via `CMD_FIX_VP_SETTINGS`.
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid value or rejection.
pub async fn write_vp_outside_ctrl<S: ByteStream>(
    session: &mut RaceSession<S>,
    val: &str,
) -> Result<(), TechnicsError> {
    let b = match val {
        "tone" => 0,
        "voice" => 1,
        other => {
            return Err(TechnicsError::InvalidArgs(format!(
                "unsupported vpOutsideCtrl: {other}"
            )));
        }
    };
    exchange_ok(
        session,
        CMD_SET_VP_OUTSIDE_CTRL,
        &[b],
        "SET_VP_OUTSIDE_CTRL",
    )
    .await?;
    exchange_ok(session, CMD_FIX_VP_SETTINGS, &[], "FIX_VP_SETTINGS").await
}

/// Write a string choice setting by ID (supports gestures, `vpConnected.*`, `mode`, `ambientMode`,
/// `outsideToggle`, `eqPreset`, `musicVideoBuffer`, `callNoiseReduction`, `autoPowerOff`,
/// `multipoint`, `connectionMode`, `voiceAssistant`, `vpOutsideCtrl`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on unknown ID, invalid option, or rejection.
pub async fn write_choice_by_id<S: ByteStream>(
    session: &mut RaceSession<S>,
    id: &str,
    value: &str,
) -> Result<(), TechnicsError> {
    match id {
        "mode" => write_outside_ctrl_mode(session, OutsideMode::from_str(value)?).await,
        "ambientMode" => write_ambient_mode(session, AmbientMode::from_str(value)?).await,
        "outsideToggle" => write_outside_toggle(session, OutsideToggleMask::from_str(value)?).await,
        "eqPreset" => write_eq_preset(session, value).await,
        "musicVideoBuffer" => write_music_video_buffer(session, value).await,
        "callNoiseReduction" => write_call_noise_reduction(session, value).await,
        "autoPowerOff" => write_auto_power_off(session, value).await,
        "multipoint" => write_multipoint(session, value).await,
        "connectionMode" => write_connection_mode(session, value).await,
        "voiceAssistant" => write_voice_assistant(session, value).await,
        "vpOutsideCtrl" => write_vp_outside_ctrl(session, value).await,
        other => {
            if let Some(spec) = find_gesture_spec(other) {
                write_gesture_setting(session, spec, value).await
            } else if let Some(mac_le) = parse_vp_connected_setting_id(other) {
                write_vp_connected(session, mac_le, value).await
            } else {
                Err(TechnicsError::InvalidArgs(format!(
                    "unsupported technics choice control: {other}"
                )))
            }
        }
    }
}

/// Reset touch keymaps on the requested earbud target(s).
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid target or rejection.
pub async fn reset_keymap<S: ByteStream>(
    session: &mut RaceSession<S>,
    target: ResetKeymapTarget,
) -> Result<(), TechnicsError> {
    write_reset_keymap(session, target).await
}
