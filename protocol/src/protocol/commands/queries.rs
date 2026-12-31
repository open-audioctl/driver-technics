//! Async RACE identity, battery, and batched query helpers for Technics `EAH-AZ100`.

use std::collections::BTreeMap;

use open_audioctl_transport::ByteStream;

use crate::protocol::{RaceSession, TechnicsError};

use super::ids::{
    CMD_CHECK_AGENT_CHANNEL, CMD_GET_ALL_DATA, CMD_GET_CLIENT_EXISTENCE, CMD_GET_CRADLE_BATTERY,
    CMD_GET_CRADLE_VERSION, CMD_GET_FW_VERSION, CMD_GET_LANG_REV, CMD_GET_MODEL_ID,
    CMD_TWS_GET_BATTERY,
};
use super::parsers::{parse_fw_version_indication, parse_get_all_data, parse_lang_rev_indication};
use super::types::{TechnicsDeviceIdentity, TwsBatteryReading};

/// Query multiple Technics getter commands in a single `GET_ALL_DATA` (`0x00F0`) RACE batch.
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport, timeout, or framing failure.
pub async fn query_all_data<S: ByteStream>(
    session: &mut RaceSession<S>,
    cmds: &[u16],
) -> Result<BTreeMap<u16, Vec<u8>>, TechnicsError> {
    let mut payload = Vec::with_capacity(1 + cmds.len() * 2);
    payload.push(u8::try_from(cmds.len()).unwrap_or(u8::MAX));
    for &c in cmds {
        payload.extend_from_slice(&c.to_le_bytes());
    }
    let resp = session
        .exchange_response(CMD_GET_ALL_DATA, &payload)
        .await?;
    parse_get_all_data(&resp)
}

/// Read live L/R earbud and charging case battery percentages over RACE.
pub async fn read_battery_live<S: ByteStream>(
    session: &mut RaceSession<S>,
    cradle_hint: Option<u8>,
) -> TwsBatteryReading {
    let agent_is_right = session
        .exchange_response(CMD_CHECK_AGENT_CHANNEL, &[])
        .await
        .ok()
        .and_then(|r| (r.len() >= 2 && r[0] == 0).then_some(r[1] == 1))
        .unwrap_or(false);

    let agent_pct = session
        .exchange_indication(CMD_TWS_GET_BATTERY, &[0])
        .await
        .ok()
        .and_then(|r| (r.len() >= 3 && r[0] == 0 && r[2] <= 100).then_some(r[2]));
    let partner_pct = session
        .exchange_indication(CMD_TWS_GET_BATTERY, &[1])
        .await
        .ok()
        .and_then(|r| (r.len() >= 3 && r[0] == 0 && r[2] <= 100).then_some(r[2]));

    let (left, right) = if agent_is_right {
        (partner_pct, agent_pct)
    } else {
        (agent_pct, partner_pct)
    };

    let case = match cradle_hint {
        Some(v) if v <= 100 => Some(v),
        _ => session
            .exchange_response(CMD_GET_CRADLE_BATTERY, &[])
            .await
            .ok()
            .and_then(|r| (r.len() >= 2 && r[0] == 0 && r[1] <= 100).then_some(r[1])),
    };

    TwsBatteryReading {
        left,
        right,
        case,
        agent_is_right,
        partner_exists: partner_pct.is_some(),
    }
}

/// Query firmware version via `CMD_GET_FW_VERSION` (`0x1C07`) for `role` (`0` = agent, `1` = partner).
pub async fn read_fw_version_role<S: ByteStream>(
    session: &mut RaceSession<S>,
    role: u8,
) -> Option<String> {
    let ind = session
        .exchange_indication(CMD_GET_FW_VERSION, &[role])
        .await
        .ok()?;
    parse_fw_version_indication(&ind)
}

/// Query Agent earbud firmware version (`role = 0`).
pub async fn read_fw_version<S: ByteStream>(session: &mut RaceSession<S>) -> Option<String> {
    read_fw_version_role(session, 0).await
}

/// Query installed voice guidance language pack revision over RACE (`0x0025`).
pub async fn read_voice_language_opt<S: ByteStream>(
    session: &mut RaceSession<S>,
) -> Option<String> {
    for lr in [0u8, 1u8] {
        if let Ok(ind) = session.exchange_indication(CMD_GET_LANG_REV, &[lr]).await
            && let Some(label) = parse_lang_rev_indication(&ind)
        {
            return Some(label);
        }
    }
    None
}

/// Read model ID, agent L/R side, partner presence, earbud/cradle firmware versions, voice language,
/// and battery levels over RACE.
pub async fn read_device_identity<S: ByteStream>(
    session: &mut RaceSession<S>,
) -> TechnicsDeviceIdentity {
    let model_id = session
        .exchange_response(CMD_GET_MODEL_ID, &[])
        .await
        .ok()
        .and_then(|r| (r.len() >= 3 && r[0] == 0).then(|| u16::from_le_bytes([r[1], r[2]])));

    let agent_is_right = session
        .exchange_response(CMD_CHECK_AGENT_CHANNEL, &[])
        .await
        .ok()
        .and_then(|r| (r.len() >= 2 && r[0] == 0).then_some(r[1] == 1))
        .unwrap_or(false);

    let partner_exists = session
        .exchange_response(CMD_GET_CLIENT_EXISTENCE, &[])
        .await
        .ok()
        .and_then(|r| (r.len() >= 2 && r[0] == 0).then_some(r[1] != 0))
        .unwrap_or(false);

    let fw_agent = read_fw_version_role(session, 0).await;
    let fw_partner = if partner_exists {
        read_fw_version_role(session, 1).await
    } else {
        None
    };

    let cradle_fw = session
        .exchange_response(CMD_GET_CRADLE_VERSION, &[])
        .await
        .ok()
        .and_then(|r| {
            if r.len() <= 1 || r[0] != 0 {
                return None;
            }
            let cleaned: Vec<u8> = r[1..]
                .iter()
                .copied()
                .filter(|&b| b >= 0x20 && b != 0x7F)
                .collect();
            let s = String::from_utf8_lossy(&cleaned).trim().to_owned();
            (!s.is_empty()).then_some(s)
        });

    let bat_agent = session
        .exchange_indication(CMD_TWS_GET_BATTERY, &[0])
        .await
        .ok()
        .and_then(|r| (r.len() >= 3 && r[0] == 0 && r[2] <= 100).then_some(r[2]));
    let bat_partner = if partner_exists {
        session
            .exchange_indication(CMD_TWS_GET_BATTERY, &[1])
            .await
            .ok()
            .and_then(|r| (r.len() >= 3 && r[0] == 0 && r[2] <= 100).then_some(r[2]))
    } else {
        None
    };

    let (fw_left, fw_right) = if agent_is_right {
        (fw_partner, fw_agent)
    } else {
        (fw_agent, fw_partner)
    };
    let (battery_left, battery_right) = if agent_is_right {
        (bat_partner, bat_agent)
    } else {
        (bat_agent, bat_partner)
    };

    let voice_lang = read_voice_language_opt(session).await;

    TechnicsDeviceIdentity {
        model_id,
        agent_is_right,
        partner_exists,
        fw_left,
        fw_right,
        cradle_fw,
        voice_lang,
        battery_left,
        battery_right,
    }
}
