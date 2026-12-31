//! Pure-Rust Airoha `AB158x` 8-band Custom PEQ DSP biquad generator and RACE writer
//! for Technics `EAH-AZ100` (`custom1` / `custom2` / `custom3`).
//!
//! Generates bit-exact fixed-point biquad coefficients across all four A2DP/LDAC sample rates
//! (44.1 / 48 / 88.2 / 96 kHz) and mirrors updates to both Agent and AWS Partner earbuds.

use std::cmp::Ordering;
use std::f64::consts::TAU;

use open_audioctl_airoha::{RACE_TYPE_CMD_EXPECT_RESP, encode_race};
use open_audioctl_transport::ByteStream;

use crate::protocol::commands::{CMD_PEQ_GET_GRP_IDX, CMD_PEQ_SET_GRP_IDX, check_ok};
use crate::protocol::{RaceSession, TechnicsError};

/// Commit PEQ `NVKey` save status on `AB158x`.
pub const CMD_HOSTAUDIO_PEQ_SAVE_STATUS: u16 = 0x09FD;
/// Write an Airoha `NVKey` entry.
pub const CMD_WRITE_NVKEY: u16 = 0x0A01;
/// Reclaim flash space prior to `NVKey` write.
pub const CMD_NVKEY_RECLAIM: u16 = 0x0A03;
/// Query available AWS relay destinations.
pub const CMD_RELAY_GET_AVA_DST: u16 = 0x0D00;
/// Relay an inner RACE command to the AWS partner earbud.
pub const CMD_RELAY_PASS_TO_DST: u16 = 0x0D01;
/// Apply realtime DSP PEQ coefficients.
pub const CMD_DSP_REALTIME_PEQ: u16 = 0x0E03;

const AWS_PEER_DST_TYPE: u8 = 0x05;
const MASTER_GAIN_DB: f64 = -7.5;
const HEADROOM_MARGIN: f64 = 1.19;
const MAX_STAGE_PEAK: f64 = 4.0;
const RESCALE_MAX_LINEAR: f64 = 8.0;
const RESCALE_CAP_DB: f64 = 18.0618;

const SAMPLE_RATES: [(u16, f64); 4] = [(1, 44_100.0), (2, 48_000.0), (5, 88_200.0), (6, 96_000.0)];

/// Internal 9-band topology of Technics `EAH-AZ100`:
/// band 0 is a `20 Hz` peaking compensation filter (`gain = -0.5 * band_110_gain`),
/// band 1 is a `110 Hz` low-shelf filter, and bands 2..8 are peaking filters (`250..12000 Hz`).
const BAND_FREQS: [f64; 9] = [
    20.0, 110.0, 250.0, 500.0, 1000.0, 2500.0, 4000.0, 8000.0, 12_000.0,
];
const BAND_QS: [f64; 9] = [1.0, 1.0, 3.0, 3.0, 3.0, 3.5, 3.5, 3.5, 3.5];
const BAND_TYPES: [u8; 9] = [2, 3, 2, 2, 2, 2, 2, 2, 2];

/// Custom EQ slot mapping for Technics `EAH-AZ100` on `AB158x` (`custom1` / `custom2` / `custom3` ONLY).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CustomEqSlot {
    /// Wire preset group index (`3`, `10`, or `11`).
    pub preset_code: u8,
    /// Stable preset string key (`"custom1"`, `"custom2"`, `"custom3"`).
    pub key: &'static str,
    /// Airoha `PeqUiDataStru` `NVKey` (`0xEF00..=0xEF02`).
    pub ui_nvkey: u16,
    /// Airoha DSP biquad coefficients `NVKey` (`0xE42C..=0xE42E`).
    pub coef_nvkey: u16,
}

impl CustomEqSlot {
    /// Resolve a writable [`CustomEqSlot`] from a wire preset byte (`3`, `10`, `11` only).
    #[must_use]
    pub const fn from_preset_code(code: u8) -> Option<Self> {
        match code {
            3 => Some(Self {
                preset_code: 3,
                key: "custom1",
                ui_nvkey: 0xEF00,
                coef_nvkey: 0xE42C,
            }),
            10 => Some(Self {
                preset_code: 10,
                key: "custom2",
                ui_nvkey: 0xEF01,
                coef_nvkey: 0xE42D,
            }),
            11 => Some(Self {
                preset_code: 11,
                key: "custom3",
                ui_nvkey: 0xEF02,
                coef_nvkey: 0xE42E,
            }),
            _ => None,
        }
    }

    /// Resolve a writable [`CustomEqSlot`] from a preset string key (`"custom1"`, `"custom2"`, `"custom3"`).
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "custom1" => Self::from_preset_code(3),
            "custom2" => Self::from_preset_code(10),
            "custom3" => Self::from_preset_code(11),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

fn peaking_biquad(fs: f64, fc: f64, q: f64, gain_db: f64) -> Biquad {
    let w0 = TAU * fc / fs;
    let a = 10.0_f64.powf(gain_db / 20.0).sqrt();
    let (sn, cs) = w0.sin_cos();
    let alpha = sn / (2.0 * q);
    let a0 = 1.0 + alpha / a;
    Biquad {
        b0: (1.0 + alpha * a) / a0,
        b1: (-2.0 * cs) / a0,
        b2: (1.0 - alpha * a) / a0,
        a1: (-2.0 * cs) / a0,
        a2: (1.0 - alpha / a) / a0,
    }
}

fn low_shelf_biquad(fs: f64, fc: f64, q: f64, gain_db: f64) -> Biquad {
    let w0 = TAU * fc / fs;
    let a = 10.0_f64.powf(gain_db / 20.0).sqrt();
    let (sn, cs) = w0.sin_cos();
    let alpha = sn / (2.0 * q);
    let beta = 2.0 * a.sqrt() * alpha;
    let a0 = (a + 1.0) + (a - 1.0) * cs + beta;
    Biquad {
        b0: (a * ((a + 1.0) - (a - 1.0) * cs + beta)) / a0,
        b1: (2.0 * a * ((a - 1.0) - (a + 1.0) * cs)) / a0,
        b2: (a * ((a + 1.0) - (a - 1.0) * cs - beta)) / a0,
        a1: (-2.0 * ((a - 1.0) + (a + 1.0) * cs)) / a0,
        a2: ((a + 1.0) + (a - 1.0) * cs - beta) / a0,
    }
}

/// Evaluate peak magnitude `max_{f=0..fs/2} |H(e^{j 2π f / fs})| * scale` using a unit-circle
/// phasor recurrence (renormalized every 256 bins for < 1e-14 drift).
fn max_cascade_magnitude(fs: f64, sections: &[Biquad], scale: f64) -> f64 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "fs is one of 44100/48000/88200/96000 Hz"
    )]
    let bins = (fs as u32) / 2;
    let dw = TAU / fs;
    let (ds, dc) = dw.sin_cos();
    let (mut c1, mut s1) = (1.0_f64, 0.0_f64);
    let mut max_mag2 = 0.0_f64;

    for bin in 0..bins {
        let c2 = c1 * c1 - s1 * s1;
        let s2 = 2.0 * s1 * c1;
        let mut mag2 = 1.0_f64;
        for s in sections {
            let nr = s.b0 + s.b1 * c1 + s.b2 * c2;
            let ni = -s.b1 * s1 - s.b2 * s2;
            let dr = 1.0 + s.a1 * c1 + s.a2 * c2;
            let di = -s.a1 * s1 - s.a2 * s2;
            mag2 *= (nr * nr + ni * ni) / (dr * dr + di * di);
        }
        if mag2 > max_mag2 {
            max_mag2 = mag2;
        }
        if bin & 0xFF == 0xFF {
            let w = dw * f64::from(bin + 1);
            let (sn, cs) = w.sin_cos();
            c1 = cs;
            s1 = sn;
        } else {
            let next_c = c1 * dc - s1 * ds;
            let next_s = s1 * dc + c1 * ds;
            c1 = next_c;
            s1 = next_s;
        }
    }
    max_mag2.sqrt() * scale
}

fn quantize_q24(x: f64, frac_bits: u32) -> f64 {
    let scale = f64::from(1u32 << frac_bits);
    let q = (x * scale + 0.5).floor().clamp(-8_388_608.0, 8_388_607.0);
    q / scale
}

fn push_i32_as_hi_lo_u16(out: &mut Vec<u16>, value: i32) {
    let bits = value.cast_unsigned();
    out.push(((bits >> 16) & 0xFFFF) as u16);
    out.push((bits & 0xFFFF) as u16);
}

/// Generate the 93 fixed-point 16-bit DSP words for one sample rate `fs` and 8 user gains (`-10..=10 dB`).
#[must_use]
pub fn generate_rate_words(fs: f64, ui_gains_db: &[i32; 8]) -> Vec<u16> {
    let mut band_gains = [0.0_f64; 9];
    band_gains[0] = f64::from(ui_gains_db[0]) * -0.5;
    for (i, &g) in ui_gains_db.iter().enumerate() {
        band_gains[i + 1] = f64::from(g);
    }

    let mut bands: Vec<(f64, f64, Biquad)> = (0..9)
        .map(|i| {
            let bq = if BAND_TYPES[i] == 3 {
                low_shelf_biquad(fs, BAND_FREQS[i], BAND_QS[i], band_gains[i])
            } else {
                peaking_biquad(fs, BAND_FREQS[i], BAND_QS[i], band_gains[i])
            };
            (band_gains[i], BAND_FREQS[i], bq)
        })
        .collect();

    let raw_sections: Vec<Biquad> = bands.iter().map(|b| b.2).collect();
    let m_max = max_cascade_magnitude(fs, &raw_sections, 1.0);
    let scale0_extra = if m_max < MAX_STAGE_PEAK {
        1.0
    } else {
        0.25 * m_max
    };

    // Match reference qsort: descending by gain, ascending by frequency on ties.
    bands.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(Ordering::Equal))
    });

    let mut quant_sections = Vec::with_capacity(9);
    let mut raw_ordered = Vec::with_capacity(9);
    let mut prod_c = 1.0_f64;
    let mut accum_inv_div = 1.0_f64;

    for (idx, (_, _, bq)) in bands.into_iter().enumerate() {
        let mut ck = bq.b0.abs().max(bq.b1.abs() * 0.5).max(bq.b2.abs());
        raw_ordered.push(bq);
        let div = if idx == 0 {
            let mut d = ck * scale0_extra * HEADROOM_MARGIN;
            let peak = max_cascade_magnitude(fs, &raw_ordered[..1], 1.0 / d);
            if peak > MAX_STAGE_PEAK {
                ck = ck.max(1.0);
                d = ck * scale0_extra * HEADROOM_MARGIN;
            }
            accum_inv_div = 1.0 / d;
            d
        } else {
            let candidate_inv = accum_inv_div / ck;
            let peak = max_cascade_magnitude(fs, &raw_ordered, candidate_inv);
            if peak > MAX_STAGE_PEAK {
                ck = ck.max(1.0);
            }
            accum_inv_div /= ck;
            ck
        };
        prod_c *= ck;
        quant_sections.push(Biquad {
            b0: quantize_q24(bq.b0 / div, 23),
            b1: quantize_q24(bq.b1 / div, 22),
            b2: quantize_q24(bq.b2 / div, 23),
            a1: quantize_q24(bq.a1, 22),
            a2: quantize_q24(bq.a2, 23),
        });
    }

    let mut words = Vec::with_capacity(93);
    words.push(9u16);
    let s31 = f64::from(1u32 << 31);
    let s30 = f64::from(1u32 << 30);
    for q in &quant_sections {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "quantized Q1.23/Q2.22 values are bounded within i32 range"
        )]
        let ints = [
            (q.b0 * s31) as i32,
            (q.b1 * s30) as i32,
            (q.b2 * s31) as i32,
            (q.a1 * s30) as i32,
            (q.a2 * s31) as i32,
        ];
        for v in ints {
            push_i32_as_hi_lo_u16(&mut words, v);
        }
    }

    // changeRescaleCofe(MASTER_GAIN_DB) for chip_mode = 0, auto_rescale = false.
    let m_db_max = 20.0 * m_max.log10();
    let (mg_db, f8) = if m_max <= RESCALE_MAX_LINEAR {
        let cap = RESCALE_CAP_DB - m_db_max;
        (MASTER_GAIN_DB.min(cap), m_max)
    } else {
        (MASTER_GAIN_DB.min(0.0), RESCALE_MAX_LINEAR)
    };
    let mg_lin = 10.0_f64.powf(mg_db / 20.0);
    let res_val = mg_lin * (scale0_extra * prod_c / m_max) * f8 * HEADROOM_MARGIN;
    let res_q = (res_val * f64::from(1u32 << 18) + 0.5)
        .floor()
        .clamp(-8_388_608.0, 8_388_607.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "res_q is clamped to 24-bit signed integer; shifted by 8 bits fits i32"
    )]
    let res_i32 = (res_q as i32) << 8;
    push_i32_as_hi_lo_u16(&mut words, res_i32);
    words
}

/// Build the 764-byte `AB158x` PEQ coefficient payload (`NVKey 0xE42C..=0xE42E`) for all 4 sample rates.
#[must_use]
pub fn build_peq_coef_payload(ui_gains_db: &[i32; 8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + SAMPLE_RATES.len() * (4 + 93 * 2));
    let rate_count = u16::try_from(SAMPLE_RATES.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&rate_count.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for (rate_id, fs) in SAMPLE_RATES {
        let words = generate_rate_words(fs, ui_gains_db);
        let word_count = u16::try_from(words.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&rate_id.to_le_bytes());
        out.extend_from_slice(&word_count.to_le_bytes());
        for w in words {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }
    out
}

/// Build the 765-byte `CMD_DSP_REALTIME_PEQ` (`0x0E03`) payload (`phase = 0` + coefficients).
#[must_use]
pub fn build_peq_realtime_payload(ui_gains_db: &[i32; 8]) -> Vec<u8> {
    let coef = build_peq_coef_payload(ui_gains_db);
    let mut out = Vec::with_capacity(1 + coef.len());
    out.push(0x00);
    out.extend_from_slice(&coef);
    out
}

/// Build the 167-byte `PeqUiDataStru` payload (`NVKey 0xEF00..=0xEF02`) for the 9 Technics bands.
#[must_use]
pub fn build_peq_ui_payload(ui_gains_db: &[i32; 8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + 9 * 18);
    // keep_rescale = 1 (matching live EAH-AZ100 NVKEY header) + 4-byte zero rescale value.
    out.extend_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x00]);
    for i in 0..9 {
        let freq = BAND_FREQS[i];
        let q = BAND_QS[i];
        let bw = freq / q;
        let gain = if i == 0 {
            f64::from(ui_gains_db[0]) * -0.5
        } else {
            f64::from(ui_gains_db[i - 1])
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "scaled frequency/gain/bw/Q values are small finite numbers"
        )]
        let (freq_i, gain_i, bw_i, q_i) = (
            (freq * 100.0) as i32,
            (gain * 100.0) as i32,
            (bw * 100.0) as i32,
            (q * 100.0) as i32,
        );
        out.push(0x01); // enable
        out.push(BAND_TYPES[i]);
        out.extend_from_slice(&freq_i.to_le_bytes());
        out.extend_from_slice(&gain_i.to_le_bytes());
        out.extend_from_slice(&bw_i.to_le_bytes());
        out.extend_from_slice(&q_i.to_le_bytes());
    }
    out
}

async fn write_nvkey_agent<S: ByteStream>(
    session: &mut RaceSession<S>,
    nvkey: u16,
    data: &[u8],
) -> Result<(), TechnicsError> {
    let len_u16 = u16::try_from(data.len())
        .map_err(|_| TechnicsError::InvalidArgs("nvkey payload exceeds u16".to_owned()))?;
    // Best-effort NVKEY flash reclaim before writing (Airoha returns 1 on success, 0 on failure).
    let _ = session
        .exchange_response(CMD_NVKEY_RECLAIM, &len_u16.to_le_bytes())
        .await;
    let mut payload = Vec::with_capacity(2 + data.len());
    payload.extend_from_slice(&nvkey.to_le_bytes());
    payload.extend_from_slice(data);
    let resp = session.exchange_response(CMD_WRITE_NVKEY, &payload).await?;
    check_ok(&resp, &format!("WRITE_NVKEY 0x{nvkey:04x}"))
}

async fn query_aws_peer_dst<S: ByteStream>(session: &mut RaceSession<S>) -> Option<(u8, u8)> {
    let resp = session
        .exchange_response(CMD_RELAY_GET_AVA_DST, &[])
        .await
        .ok()?;
    for &[dst_type, dst_id] in resp.as_chunks::<2>().0 {
        if dst_type == AWS_PEER_DST_TYPE {
            return Some((dst_type, dst_id));
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayCheck {
    ZeroStatus,
    BestEffort,
}

async fn relay_cmd_to_partner<S: ByteStream>(
    session: &mut RaceSession<S>,
    dst: (u8, u8),
    inner_race_id: u16,
    inner_payload: &[u8],
    check: RelayCheck,
) -> Result<(), TechnicsError> {
    let inner = encode_race(RACE_TYPE_CMD_EXPECT_RESP, inner_race_id, inner_payload);
    let mut relay_payload = Vec::with_capacity(2 + inner.len());
    relay_payload.push(dst.0);
    relay_payload.push(dst.1);
    relay_payload.extend_from_slice(&inner);
    let frame = session
        .exchange_relay(CMD_RELAY_PASS_TO_DST, &relay_payload, inner_race_id)
        .await?;
    if check == RelayCheck::ZeroStatus {
        check_ok(&frame.payload, &format!("RELAY 0x{inner_race_id:04x}"))?;
    }
    Ok(())
}

/// Apply an 8-band Custom EQ curve (`-10..=10 dB`) in real time and persist both DSP biquad
/// coefficients (`0xE42C..=0xE42E`) and UI band data (`0xEF00..=0xEF02`) to Agent and Partner.
///
/// # Errors
///
/// Returns [`TechnicsError`] if no custom slot is active/specified, gains are out of range, or
/// the device rejects a RACE command.
pub async fn apply_and_save_custom_eq<S: ByteStream>(
    session: &mut RaceSession<S>,
    requested_slot: Option<&str>,
    ui_gains_db: &[i32; 8],
) -> Result<(), TechnicsError> {
    for (idx, &g) in ui_gains_db.iter().enumerate() {
        if !(-10..=10).contains(&g) {
            return Err(TechnicsError::InvalidArgs(format!(
                "technics eq band {idx} out of range -10..=10 dB: {g}"
            )));
        }
    }

    let cur_resp = session
        .exchange_response(CMD_PEQ_GET_GRP_IDX, &[0x00, 0x00])
        .await?;
    let active_code = if cur_resp.len() >= 4 && cur_resp[2] == 0 {
        cur_resp[3]
    } else {
        0
    };
    let slot = match requested_slot {
        Some(key) => CustomEqSlot::from_key(key).ok_or_else(|| {
            TechnicsError::InvalidArgs(format!("unsupported technics custom eq slot: {key}"))
        })?,
        None => CustomEqSlot::from_preset_code(active_code).ok_or_else(|| {
            TechnicsError::InvalidArgs(
                "select a custom eq preset (custom1-custom3) before editing curve".to_owned(),
            )
        })?,
    };

    if active_code != slot.preset_code {
        let r = session
            .exchange_response(CMD_PEQ_SET_GRP_IDX, &[0x00, 0x00, slot.preset_code])
            .await?;
        if r.get(2).copied() != Some(0) {
            return Err(TechnicsError::Protocol(format!(
                "SET_PEQ_GRP_IDX({}) failed: {r:02x?}",
                slot.key
            )));
        }
    }

    let coef_payload = build_peq_coef_payload(ui_gains_db);
    let ui_payload = build_peq_ui_payload(ui_gains_db);
    let mut rt_payload = Vec::with_capacity(1 + coef_payload.len());
    rt_payload.push(0x00);
    rt_payload.extend_from_slice(&coef_payload);

    // 1. Live DSP preview / update.
    let rt_resp = session
        .exchange_response(CMD_DSP_REALTIME_PEQ, &rt_payload)
        .await?;
    check_ok(&rt_resp, "DSP_REALTIME_PEQ")?;

    // 2. Persist DSP coefficients & commit status on Agent.
    write_nvkey_agent(session, slot.coef_nvkey, &coef_payload).await?;
    let coef_nv_bytes = slot.coef_nvkey.to_le_bytes();
    let save_resp = session
        .exchange_response(
            CMD_HOSTAUDIO_PEQ_SAVE_STATUS,
            &[0x00, coef_nv_bytes[0], coef_nv_bytes[1]],
        )
        .await?;
    check_ok(&save_resp, "HOSTAUDIO_PEQ_SAVE_STATUS")?;

    // 3. Persist UI bands on Agent.
    write_nvkey_agent(session, slot.ui_nvkey, &ui_payload).await?;

    // 4. Mirror coefficients and UI bands to AWS Partner when connected.
    if let Some(peer) = query_aws_peer_dst(session).await {
        mirror_custom_eq_to_partner(session, peer, slot, &coef_payload, &ui_payload).await?;
    }

    Ok(())
}

async fn mirror_custom_eq_to_partner<S: ByteStream>(
    session: &mut RaceSession<S>,
    peer: (u8, u8),
    slot: CustomEqSlot,
    coef_payload: &[u8],
    ui_payload: &[u8],
) -> Result<(), TechnicsError> {
    let coef_nv_bytes = slot.coef_nvkey.to_le_bytes();
    let coef_len = u16::try_from(coef_payload.len()).unwrap_or(u16::MAX);
    let ui_len = u16::try_from(ui_payload.len()).unwrap_or(u16::MAX);

    let mut coef_write = Vec::with_capacity(2 + coef_payload.len());
    coef_write.extend_from_slice(&coef_nv_bytes);
    coef_write.extend_from_slice(coef_payload);

    let mut ui_write = Vec::with_capacity(2 + ui_payload.len());
    ui_write.extend_from_slice(&slot.ui_nvkey.to_le_bytes());
    ui_write.extend_from_slice(ui_payload);

    let _ = relay_cmd_to_partner(
        session,
        peer,
        CMD_NVKEY_RECLAIM,
        &coef_len.to_le_bytes(),
        RelayCheck::BestEffort,
    )
    .await;
    relay_cmd_to_partner(
        session,
        peer,
        CMD_WRITE_NVKEY,
        &coef_write,
        RelayCheck::ZeroStatus,
    )
    .await?;
    relay_cmd_to_partner(
        session,
        peer,
        CMD_HOSTAUDIO_PEQ_SAVE_STATUS,
        &[0x00, coef_nv_bytes[0], coef_nv_bytes[1]],
        RelayCheck::ZeroStatus,
    )
    .await?;
    let _ = relay_cmd_to_partner(
        session,
        peer,
        CMD_NVKEY_RECLAIM,
        &ui_len.to_le_bytes(),
        RelayCheck::BestEffort,
    )
    .await;
    relay_cmd_to_partner(
        session,
        peer,
        CMD_WRITE_NVKEY,
        &ui_write,
        RelayCheck::ZeroStatus,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::commands::parse_peq_ui_bands;

    #[test]
    fn custom_eq_slot_only_allows_custom1_custom2_custom3() {
        assert_eq!(
            CustomEqSlot::from_preset_code(3).map(|s| (s.key, s.ui_nvkey, s.coef_nvkey)),
            Some(("custom1", 0xEF00, 0xE42C))
        );
        assert_eq!(
            CustomEqSlot::from_preset_code(10).map(|s| (s.key, s.ui_nvkey, s.coef_nvkey)),
            Some(("custom2", 0xEF01, 0xE42D))
        );
        assert_eq!(
            CustomEqSlot::from_preset_code(11).map(|s| (s.key, s.ui_nvkey, s.coef_nvkey)),
            Some(("custom3", 0xEF02, 0xE42E))
        );
        for code in [0u8, 1, 2, 4, 5, 9, 12] {
            assert!(CustomEqSlot::from_preset_code(code).is_none());
        }
        assert!(CustomEqSlot::from_key("direct").is_none());
        assert!(CustomEqSlot::from_key("bass").is_none());
        assert!(CustomEqSlot::from_key("custom4").is_none());
    }

    #[test]
    fn matches_live_captured_az100_flat_and_boosted_biquad_coefficients_bit_for_bit() {
        // Live captured 44.1 kHz band 0 + band 1 + rescale from EAH-AZ100 NVKEY 0xE42C (all 0 dB).
        let flat_441 = generate_rate_words(44_100.0, &[0; 8]);
        assert_eq!(flat_441.len(), 93);
        assert_eq!(flat_441[0], 9);
        assert_eq!(
            &flat_441[1..11],
            &[
                0x6b90, 0x2200, 0x9497, 0x2700, 0x6b41, 0xc800, 0x802e, 0xc100, 0x7fa2, 0xc300
            ]
        );
        assert_eq!(
            &flat_441[11..21],
            &[
                0x7fff, 0xff00, 0x8102, 0xc300, 0x7e02, 0x7600, 0x8102, 0xc300, 0x7e02, 0x7600
            ]
        );
        assert_eq!(&flat_441[91..93], &[0x0201, 0xdd00]);

        // Live captured 48 kHz band 0 (110 Hz +10 dB), band 7 (12 kHz 0 dB), band 8 (20 Hz -5 dB),
        // and rescale from EAH-AZ100 NVKEY 0xE42E ([+10, +8, 0, 0, 0, 0, 0, 0]).
        let boost_48 = generate_rate_words(48_000.0, &[10, 8, 0, 0, 0, 0, 0, 0]);
        assert_eq!(boost_48.len(), 93);
        assert_eq!(
            &boost_48[1..11],
            &[
                0x6b90, 0x2200, 0x957a, 0xba00, 0x6984, 0x7900, 0x80b1, 0xdc00, 0x7ea0, 0x1600
            ]
        );
        assert_eq!(
            &boost_48[71..81],
            &[
                0x7fff, 0xff00, 0x0000, 0x0000, 0x6000, 0x0000, 0x0000, 0x0000, 0x6000, 0x0000
            ]
        );
        assert_eq!(
            &boost_48[81..91],
            &[
                0x7fff, 0xff00, 0x8020, 0x3f00, 0x7fbf, 0xbb00, 0x8039, 0x3600, 0x7f8d, 0xcd00
            ]
        );
        assert_eq!(&boost_48[91..93], &[0x0206, 0x5200]);

        // Payload length checks (4 rates * (4 + 186) + 4 = 764 bytes).
        assert_eq!(
            build_peq_coef_payload(&[10, 8, 0, 0, 0, 0, 0, 0]).len(),
            764
        );
        assert_eq!(build_peq_realtime_payload(&[0; 8]).len(), 765);
    }

    #[test]
    fn ui_payload_roundtrips_through_parse_peq_ui_bands() {
        let gains = [10, 8, -3, 0, 4, -7, 2, -10];
        let ui = build_peq_ui_payload(&gains);
        assert_eq!(ui.len(), 167);
        let mut nv_resp = u16::try_from(ui.len()).expect("len").to_le_bytes().to_vec();
        nv_resp.extend_from_slice(&ui);
        assert_eq!(parse_peq_ui_bands(&nv_resp), Some(gains));
    }
}
