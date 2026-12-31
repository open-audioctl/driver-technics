//! Deterministic in-memory Airoha/Panasonic RACE responder implementing [`ByteStream`]
//! for offline `--fixture-dir` mode, conformance checks, and integration testing.

use std::collections::VecDeque;
use std::time::Duration;

use open_audioctl_airoha::{
    RACE_TYPE_IND, RACE_TYPE_RESP, RaceFrame, encode_race, take_race_frame,
};
use open_audioctl_transport::{BoxFuture, ByteStream, TransportError};

use crate::protocol::commands::{
    CMD_CHECK_AGENT_CHANNEL, CMD_FIND_ME, CMD_FIX_OUTSIDECTRL, CMD_FIX_VP_SETTINGS,
    CMD_GET_A2DP_OPTION, CMD_GET_ADAPTIVE_ANC, CMD_GET_ALL_DATA, CMD_GET_AMBIENT_MODE,
    CMD_GET_ASSISTANT, CMD_GET_AUTO_PWROFF, CMD_GET_CLIENT_EXISTENCE, CMD_GET_CODEC_INFO,
    CMD_GET_COLOR, CMD_GET_CONNECTED_DEVICES, CMD_GET_CRADLE_BATTERY, CMD_GET_CRADLE_VERSION,
    CMD_GET_FW_VERSION, CMD_GET_JUSTMYVOICE, CMD_GET_KEY_ENABLE, CMD_GET_KEYMAP, CMD_GET_LANG_REV,
    CMD_GET_LE_AUDIO, CMD_GET_LED_FLASH, CMD_GET_MODEL_ID, CMD_GET_MULTI_POINT,
    CMD_GET_MUSICVIDEO_BUFFER, CMD_GET_NC_ADJUST, CMD_GET_NOISE_REDUCTION, CMD_GET_OUTSIDE_CTRL,
    CMD_GET_OUTSIDE_TOGGLE, CMD_GET_RINGTONE_WHILE_TALKING, CMD_GET_SAFE_MAX_VOL,
    CMD_GET_SPATIAL_AUDIO, CMD_GET_SWITCH_WHILE_PLAYING, CMD_GET_VP_SETTINGS,
    CMD_GET_WEARING_DETECTION3, CMD_INIT_KEYMAP, CMD_PEQ_GET_GRP_IDX, CMD_PEQ_SET_GRP_IDX,
    CMD_READ_NVKEY, CMD_SET_A2DP_OPTION, CMD_SET_ADAPTIVE_ANC, CMD_SET_AMBIENT_MODE,
    CMD_SET_ASSISTANT, CMD_SET_AUTO_PWROFF, CMD_SET_JUSTMYVOICE, CMD_SET_KEY_ENABLE,
    CMD_SET_KEYMAP, CMD_SET_LE_AUDIO, CMD_SET_LED_FLASH, CMD_SET_MULTI_POINT,
    CMD_SET_MUSICVIDEO_BUFFER, CMD_SET_NC_ADJUST, CMD_SET_NOISE_REDUCTION, CMD_SET_OUTSIDE_CTRL,
    CMD_SET_OUTSIDE_TOGGLE, CMD_SET_RINGTONE_WHILE_TALKING, CMD_SET_SAFE_MAX_VOL,
    CMD_SET_SPATIAL_AUDIO, CMD_SET_SWITCH_WHILE_PLAYING, CMD_SET_VP_CONNECTED,
    CMD_SET_VP_OUTSIDE_CTRL, CMD_SET_VP_VOLUME, CMD_SET_WEARING_DETECTION3, CMD_TWS_GET_BATTERY,
};
use crate::protocol::peq::{
    CMD_DSP_REALTIME_PEQ, CMD_HOSTAUDIO_PEQ_SAVE_STATUS, CMD_NVKEY_RECLAIM, CMD_RELAY_GET_AVA_DST,
    CMD_RELAY_PASS_TO_DST, CMD_WRITE_NVKEY, build_peq_ui_payload,
};

const DEFAULT_LEFT_KEYMAP: [u8; 12] = [16, 17, 18, 35, 48, 0, 0, 49, 0, 65, 66, 64];
const DEFAULT_RIGHT_KEYMAP: [u8; 12] = [16, 18, 17, 35, 48, 0, 0, 49, 0, 65, 66, 64];

/// Mutable hardware state simulated by [`FixtureRaceStream`].
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "models flat hardware register flags on Technics EAH-AZ100"
)]
pub struct FixtureDeviceState {
    /// Hardware model ID (`0x00A0` JP or `0x00A1` Global).
    pub model_id: u16,
    /// Agent side (`true` = Right, `false` = Left).
    pub agent_is_right: bool,
    /// Whether AWS Partner earbud is connected.
    pub partner_exists: bool,
    /// Left earbud battery (`0..=100`).
    pub battery_left: u8,
    /// Right earbud battery (`0..=100`).
    pub battery_right: u8,
    /// Charging cradle battery (`0..=100`).
    pub battery_case: u8,
    /// Left earbud firmware version (`0x1C07`).
    pub fw_left: String,
    /// Right earbud firmware version (`0x1C07`).
    pub fw_right: String,
    /// Cradle firmware version (`0x0061`).
    pub fw_cradle: String,
    /// Installed voice prompt version (`0x0025`, e.g. `"VG_JA_01.00"`).
    pub voice_lang_ver: String,
    /// Voice language code byte.
    pub voice_lang_code: u8,
    /// Outside sound mode byte (`0=off, 1=anc, 2=ambient`).
    pub mode: u8,
    /// Manual ANC level (`1..=100`).
    pub anc_level: u8,
    /// Ambient level (`1..=100`).
    pub ambient_level: u8,
    /// Adaptive ANC flag.
    pub adaptive_anc: bool,
    /// Ambient mode (`0=transparent, 1=attention`).
    pub ambient_mode: u8,
    /// Pause music in attention mode.
    pub ambient_pause_music: bool,
    /// Raw ANC calibration byte (`20..=40`, `32` = 0 dB).
    pub anc_adjust_raw: u8,
    /// Touch-cycle bitmask (`3/5/6/7`).
    pub outside_toggle: u8,
    /// Active PEQ preset byte (`0,1,2,3,4,5,9,10,11`).
    pub eq_preset: u8,
    /// Custom EQ `NVKey` payloads for `custom1`/`custom2`/`custom3`.
    pub custom_ui_nvkeys: [Vec<u8>; 3],
    /// Spatial audio flag.
    pub spatial_audio: bool,
    /// Head tracking flag.
    pub head_tracking: bool,
    /// Music/video latency buffer byte (`0/1/2`).
    pub music_video_buffer: u8,
    /// Voice Focus AI flag.
    pub voice_focus_ai: bool,
    /// Call noise reduction high flag.
    pub call_nr_high: bool,
    /// Wearing pause flag.
    pub wearing_pause: bool,
    /// Touch when off-ear flag.
    pub touch_when_off_ear: bool,
    /// Wearing resume flag.
    pub wearing_resume: bool,
    /// Touch sensors master flag.
    pub touch_sensors: bool,
    /// LED flash flag.
    pub led_flash: bool,
    /// Voice assistant byte (`0xFF/1/2`).
    pub voice_assistant: u8,
    /// Voice prompt volume (`1..=15`).
    pub vp_volume: u8,
    /// Outside control voice prompt (`0=tone, 1=voice`).
    pub vp_outside_ctrl: u8,
    /// Per-device VP connection records `(mac_le, name, announce_code)`.
    pub vp_devices: Vec<([u8; 6], String, u8)>,
    /// Left earbud 12-byte keymap.
    pub keymap_left: [u8; 12],
    /// Right earbud 12-byte keymap.
    pub keymap_right: [u8; 12],
    /// Auto power-off `(enabled, minutes)`.
    pub auto_power_off: (u8, u8),
    /// Safe max volume (`25..=100`).
    pub safe_max_volume: u8,
    /// Multipoint byte (`0=off, 1=two, 2=three`).
    pub multipoint: u8,
    /// Connection mode byte (`0=conn, 1=quality, 17=ldac`).
    pub connection_mode: u8,
    /// LE Audio flag.
    pub le_audio: bool,
    /// Switch while playing flag.
    pub switch_while_playing: bool,
    /// Ringtone while talking flag.
    pub ringtone_while_talking: bool,
    /// Housing color code (`11` = black).
    pub color: u8,
    /// Last Find Me command payload received.
    pub last_find_me: Option<[u8; 3]>,
}

impl Default for FixtureDeviceState {
    fn default() -> Self {
        Self {
            model_id: 0x00A1,
            agent_is_right: true,
            partner_exists: true,
            battery_left: 85,
            battery_right: 78,
            battery_case: 80,
            fw_left: "JNZ1ZE 1.040".to_owned(),
            fw_right: "JNZ1ZE 1.040".to_owned(),
            fw_cradle: "CS1.012".to_owned(),
            voice_lang_ver: "VG_JA_01.00".to_owned(),
            voice_lang_code: 0,
            mode: 1,
            anc_level: 80,
            ambient_level: 70,
            adaptive_anc: false,
            ambient_mode: 0,
            ambient_pause_music: false,
            anc_adjust_raw: 32,
            outside_toggle: 6,
            eq_preset: 11, // custom3
            custom_ui_nvkeys: [
                build_peq_ui_payload(&[0; 8]),
                build_peq_ui_payload(&[2, 1, 0, 0, 0, 1, 2, 1]),
                build_peq_ui_payload(&[10, 8, 0, 0, 0, 0, 0, 0]),
            ],
            spatial_audio: false,
            head_tracking: false,
            music_video_buffer: 0,
            voice_focus_ai: true,
            call_nr_high: false,
            wearing_pause: true,
            touch_when_off_ear: false,
            wearing_resume: true,
            touch_sensors: true,
            led_flash: true,
            voice_assistant: 1,
            vp_volume: 10,
            vp_outside_ctrl: 1,
            vp_devices: vec![(
                [0x06, 0x05, 0x04, 0x03, 0x02, 0x01],
                "Workstation".to_owned(),
                3,
            )],
            keymap_left: DEFAULT_LEFT_KEYMAP,
            keymap_right: DEFAULT_RIGHT_KEYMAP,
            auto_power_off: (1, 10),
            safe_max_volume: 100,
            multipoint: 1,
            connection_mode: 17,
            le_audio: false,
            switch_while_playing: true,
            ringtone_while_talking: true,
            color: 11,
            last_find_me: None,
        }
    }
}

/// Stateful in-memory RACE stream implementing [`ByteStream`].
pub struct FixtureRaceStream {
    state: FixtureDeviceState,
    rx_wire: Vec<u8>,
    tx_queue: VecDeque<u8>,
}

impl FixtureRaceStream {
    /// Construct a new fixture stream from `state`.
    #[must_use]
    pub fn new(state: FixtureDeviceState) -> Self {
        Self {
            state,
            rx_wire: Vec::with_capacity(1024),
            tx_queue: VecDeque::with_capacity(2048),
        }
    }

    fn push_frame(&mut self, pkt_type: u8, race_id: u16, payload: &[u8]) {
        let encoded = encode_race(pkt_type, race_id, payload);
        self.tx_queue.extend(encoded);
    }

    fn getter_entry(&self, cmd: u16) -> Option<Vec<u8>> {
        match cmd {
            CMD_GET_COLOR => Some(vec![0, self.state.color]),
            CMD_GET_AUTO_PWROFF => Some(vec![
                0,
                self.state.auto_power_off.0,
                self.state.auto_power_off.1,
            ]),
            CMD_GET_ASSISTANT => Some(vec![0, self.state.voice_assistant]),
            CMD_GET_OUTSIDE_CTRL => Some(vec![
                0,
                self.state.mode,
                self.state.anc_level,
                self.state.ambient_level,
            ]),
            CMD_GET_A2DP_OPTION => Some(vec![0, self.state.connection_mode]),
            CMD_GET_LED_FLASH => Some(vec![0, u8::from(self.state.led_flash)]),
            CMD_GET_OUTSIDE_TOGGLE => Some(vec![0, self.state.outside_toggle]),
            CMD_GET_KEY_ENABLE => Some(vec![0, u8::from(self.state.touch_sensors)]),
            CMD_GET_AMBIENT_MODE => Some(vec![
                0,
                self.state.ambient_mode,
                u8::from(self.state.ambient_pause_music),
            ]),
            CMD_GET_JUSTMYVOICE => Some(vec![0, u8::from(self.state.voice_focus_ai)]),
            CMD_GET_MULTI_POINT => Some(vec![0, self.state.multipoint]),
            CMD_GET_NOISE_REDUCTION => Some(vec![0, u8::from(self.state.call_nr_high)]),
            CMD_GET_NC_ADJUST => Some(vec![0, self.state.anc_adjust_raw]),
            CMD_GET_MUSICVIDEO_BUFFER => Some(vec![0, self.state.music_video_buffer]),
            CMD_GET_CRADLE_BATTERY => Some(vec![0, self.state.battery_case]),
            CMD_GET_WEARING_DETECTION3 => Some(vec![
                0,
                1,
                u8::from(self.state.wearing_pause),
                u8::from(self.state.touch_when_off_ear),
                u8::from(self.state.wearing_resume),
            ]),
            CMD_GET_SWITCH_WHILE_PLAYING => {
                Some(vec![0, u8::from(self.state.switch_while_playing)])
            }
            CMD_GET_RINGTONE_WHILE_TALKING => {
                Some(vec![0, u8::from(self.state.ringtone_while_talking)])
            }
            CMD_GET_LE_AUDIO => Some(vec![0, u8::from(self.state.le_audio)]),
            CMD_GET_CRADLE_VERSION => {
                let mut v = vec![0];
                v.extend_from_slice(self.state.fw_cradle.as_bytes());
                Some(v)
            }
            CMD_GET_SPATIAL_AUDIO => Some(vec![
                0,
                u8::from(self.state.spatial_audio),
                u8::from(self.state.head_tracking),
            ]),
            _ => None,
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles complete Technics EAH-AZ100 RACE command table for offline fixture mode"
    )]
    fn handle_frame(&mut self, frame: &RaceFrame) {
        match frame.race_id {
            CMD_GET_MODEL_ID => {
                let [lo, hi] = self.state.model_id.to_le_bytes();
                self.push_frame(RACE_TYPE_RESP, CMD_GET_MODEL_ID, &[0, lo, hi]);
            }
            CMD_GET_ALL_DATA => {
                let count = usize::from(frame.payload.first().copied().unwrap_or(0));
                let mut entries = Vec::new();
                let mut emitted = 0u8;
                for i in 0..count {
                    let pos = 1 + i * 2;
                    if pos + 2 > frame.payload.len() {
                        break;
                    }
                    let cmd = u16::from_le_bytes([frame.payload[pos], frame.payload[pos + 1]]);
                    if let Some(data) = self.getter_entry(cmd) {
                        emitted = emitted.saturating_add(1);
                        entries.extend_from_slice(&cmd.to_le_bytes());
                        entries.push(u8::try_from(data.len()).unwrap_or(u8::MAX));
                        entries.extend_from_slice(&data);
                    }
                }
                let mut out = Vec::with_capacity(2 + entries.len());
                out.push(0);
                out.push(emitted);
                out.extend_from_slice(&entries);
                self.push_frame(RACE_TYPE_RESP, CMD_GET_ALL_DATA, &out);
            }
            CMD_GET_ADAPTIVE_ANC => {
                self.push_frame(
                    RACE_TYPE_RESP,
                    CMD_GET_ADAPTIVE_ANC,
                    &[0, u8::from(self.state.adaptive_anc)],
                );
            }
            CMD_SET_ADAPTIVE_ANC => {
                self.state.adaptive_anc = frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_ADAPTIVE_ANC, &[0]);
            }
            CMD_GET_OUTSIDE_CTRL => {
                let entry = self.getter_entry(CMD_GET_OUTSIDE_CTRL).unwrap_or_default();
                self.push_frame(RACE_TYPE_RESP, CMD_GET_OUTSIDE_CTRL, &entry);
            }
            CMD_SET_OUTSIDE_CTRL => {
                if frame.payload.len() >= 3 {
                    self.state.mode = frame.payload[0];
                    self.state.anc_level = frame.payload[1];
                    self.state.ambient_level = frame.payload[2];
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_OUTSIDE_CTRL, &[0]);
            }
            CMD_FIX_OUTSIDECTRL => {
                self.push_frame(RACE_TYPE_RESP, CMD_FIX_OUTSIDECTRL, &[0]);
            }
            CMD_GET_AMBIENT_MODE => {
                let entry = self.getter_entry(CMD_GET_AMBIENT_MODE).unwrap_or_default();
                self.push_frame(RACE_TYPE_RESP, CMD_GET_AMBIENT_MODE, &entry);
            }
            CMD_SET_AMBIENT_MODE => {
                if frame.payload.len() >= 2 {
                    self.state.ambient_mode = frame.payload[0];
                    self.state.ambient_pause_music = frame.payload[1] != 0;
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_AMBIENT_MODE, &[0]);
            }
            CMD_SET_NC_ADJUST => {
                if let Some(&raw) = frame.payload.first() {
                    self.state.anc_adjust_raw = raw;
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_NC_ADJUST, &[0]);
            }
            CMD_SET_OUTSIDE_TOGGLE => {
                if let Some(&mask) = frame.payload.first() {
                    self.state.outside_toggle = mask;
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_OUTSIDE_TOGGLE, &[0]);
            }
            CMD_PEQ_GET_GRP_IDX => {
                self.push_frame(
                    RACE_TYPE_RESP,
                    CMD_PEQ_GET_GRP_IDX,
                    &[0, 0, 0, self.state.eq_preset],
                );
            }
            CMD_PEQ_SET_GRP_IDX => {
                if let Some(&code) = frame.payload.get(2) {
                    self.state.eq_preset = code;
                }
                self.push_frame(RACE_TYPE_RESP, CMD_PEQ_SET_GRP_IDX, &[0, 0, 0]);
            }
            CMD_READ_NVKEY => {
                let nv = u16::from_le_bytes([
                    frame.payload.first().copied().unwrap_or(0),
                    frame.payload.get(1).copied().unwrap_or(0),
                ]);
                let data = match nv {
                    0xEF00 => &self.state.custom_ui_nvkeys[0],
                    0xEF01 => &self.state.custom_ui_nvkeys[1],
                    0xEF02 => &self.state.custom_ui_nvkeys[2],
                    _ => {
                        self.push_frame(RACE_TYPE_RESP, CMD_READ_NVKEY, &[0, 0]);
                        return;
                    }
                };
                let mut resp = u16::try_from(data.len())
                    .unwrap_or(u16::MAX)
                    .to_le_bytes()
                    .to_vec();
                resp.extend_from_slice(data);
                self.push_frame(RACE_TYPE_RESP, CMD_READ_NVKEY, &resp);
            }
            CMD_DSP_REALTIME_PEQ => {
                self.push_frame(RACE_TYPE_RESP, CMD_DSP_REALTIME_PEQ, &[0]);
            }
            CMD_NVKEY_RECLAIM => {
                self.push_frame(RACE_TYPE_RESP, CMD_NVKEY_RECLAIM, &[1]);
            }
            CMD_WRITE_NVKEY => {
                if frame.payload.len() >= 2 {
                    let nv = u16::from_le_bytes([frame.payload[0], frame.payload[1]]);
                    let body = frame.payload[2..].to_vec();
                    match nv {
                        0xEF00 => self.state.custom_ui_nvkeys[0] = body,
                        0xEF01 => self.state.custom_ui_nvkeys[1] = body,
                        0xEF02 => self.state.custom_ui_nvkeys[2] = body,
                        _ => {}
                    }
                }
                self.push_frame(RACE_TYPE_RESP, CMD_WRITE_NVKEY, &[0]);
            }
            CMD_HOSTAUDIO_PEQ_SAVE_STATUS => {
                self.push_frame(RACE_TYPE_RESP, CMD_HOSTAUDIO_PEQ_SAVE_STATUS, &[0]);
            }
            CMD_RELAY_GET_AVA_DST => {
                if self.state.partner_exists {
                    self.push_frame(RACE_TYPE_RESP, CMD_RELAY_GET_AVA_DST, &[0x05, 0x04]);
                } else {
                    self.push_frame(RACE_TYPE_RESP, CMD_RELAY_GET_AVA_DST, &[]);
                }
            }
            CMD_RELAY_PASS_TO_DST => {
                let inner_id = if frame.payload.len() >= 8 {
                    u16::from_le_bytes([frame.payload[6], frame.payload[7]])
                } else {
                    0
                };
                let inner_resp = encode_race(
                    RACE_TYPE_RESP,
                    inner_id,
                    &[u8::from(inner_id == CMD_NVKEY_RECLAIM)],
                );
                let mut ind = vec![0x05, 0x04];
                ind.extend_from_slice(&inner_resp);
                self.push_frame(RACE_TYPE_RESP, CMD_RELAY_PASS_TO_DST, &[0]);
                self.push_frame(RACE_TYPE_IND, CMD_RELAY_PASS_TO_DST, &ind);
            }
            CMD_GET_SPATIAL_AUDIO => {
                let entry = self.getter_entry(CMD_GET_SPATIAL_AUDIO).unwrap_or_default();
                self.push_frame(RACE_TYPE_RESP, CMD_GET_SPATIAL_AUDIO, &entry);
            }
            CMD_SET_SPATIAL_AUDIO => {
                if frame.payload.len() >= 2 {
                    self.state.spatial_audio = frame.payload[0] != 0;
                    self.state.head_tracking = frame.payload[1] != 0;
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_SPATIAL_AUDIO, &[0]);
            }
            CMD_SET_MUSICVIDEO_BUFFER => {
                self.state.music_video_buffer = frame.payload.first().copied().unwrap_or(0);
                self.push_frame(RACE_TYPE_RESP, CMD_SET_MUSICVIDEO_BUFFER, &[0]);
            }
            CMD_SET_JUSTMYVOICE => {
                self.state.voice_focus_ai = frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_JUSTMYVOICE, &[0]);
            }
            CMD_SET_NOISE_REDUCTION => {
                self.state.call_nr_high = frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_NOISE_REDUCTION, &[0]);
            }
            CMD_GET_WEARING_DETECTION3 => {
                let entry = self
                    .getter_entry(CMD_GET_WEARING_DETECTION3)
                    .unwrap_or_default();
                self.push_frame(RACE_TYPE_RESP, CMD_GET_WEARING_DETECTION3, &entry);
            }
            CMD_SET_WEARING_DETECTION3 => {
                if frame.payload.len() >= 4 {
                    self.state.wearing_pause = frame.payload[1] != 0;
                    self.state.touch_when_off_ear = frame.payload[2] != 0;
                    self.state.wearing_resume = frame.payload[3] != 0;
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_WEARING_DETECTION3, &[0]);
            }
            CMD_SET_KEY_ENABLE => {
                self.state.touch_sensors = frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_KEY_ENABLE, &[0]);
            }
            CMD_SET_LED_FLASH => {
                self.state.led_flash = frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_LED_FLASH, &[0]);
            }
            CMD_SET_ASSISTANT => {
                self.state.voice_assistant = frame.payload.first().copied().unwrap_or(0xFF);
                self.push_frame(RACE_TYPE_RESP, CMD_SET_ASSISTANT, &[0]);
            }
            CMD_GET_VP_SETTINGS => {
                let mut resp = vec![
                    0,
                    self.state.vp_volume,
                    self.state.vp_outside_ctrl,
                    u8::try_from(self.state.vp_devices.len()).unwrap_or(0),
                ];
                for (mac_le, name, code) in &self.state.vp_devices {
                    resp.extend_from_slice(mac_le);
                    let mut name_buf = [0u8; 32];
                    let bytes = name.as_bytes();
                    let n = bytes.len().min(31);
                    name_buf[..n].copy_from_slice(&bytes[..n]);
                    resp.extend_from_slice(&name_buf);
                    resp.push(*code);
                }
                self.push_frame(RACE_TYPE_RESP, CMD_GET_VP_SETTINGS, &resp);
            }
            CMD_SET_VP_VOLUME => {
                self.state.vp_volume = frame.payload.first().copied().unwrap_or(8);
                self.push_frame(RACE_TYPE_RESP, CMD_SET_VP_VOLUME, &[0]);
            }
            CMD_SET_VP_OUTSIDE_CTRL => {
                self.state.vp_outside_ctrl = frame.payload.first().copied().unwrap_or(1);
                self.push_frame(RACE_TYPE_RESP, CMD_SET_VP_OUTSIDE_CTRL, &[0]);
            }
            CMD_SET_VP_CONNECTED => {
                if frame.payload.len() >= 7 {
                    let mac = &frame.payload[..6];
                    let code = frame.payload[6];
                    for (rec_mac, _, rec_code) in &mut self.state.vp_devices {
                        if rec_mac.as_slice() == mac {
                            *rec_code = code;
                        }
                    }
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_VP_CONNECTED, &[0]);
            }
            CMD_FIX_VP_SETTINGS => {
                self.push_frame(RACE_TYPE_RESP, CMD_FIX_VP_SETTINGS, &[0]);
            }
            CMD_GET_KEYMAP => {
                let side = frame.payload.first().copied().unwrap_or(0);
                self.push_frame(RACE_TYPE_RESP, CMD_GET_KEYMAP, &[0]);
                let raw = if side == 0 {
                    self.state.keymap_left
                } else {
                    self.state.keymap_right
                };
                let mut ind = vec![0, side, 0];
                ind.extend_from_slice(&raw);
                self.push_frame(RACE_TYPE_IND, CMD_GET_KEYMAP, &ind);
            }
            CMD_SET_KEYMAP => {
                let side = frame.payload.first().copied().unwrap_or(0);
                if frame.payload.len() >= 14 {
                    if side == 0 {
                        self.state
                            .keymap_left
                            .copy_from_slice(&frame.payload[2..14]);
                    } else {
                        self.state
                            .keymap_right
                            .copy_from_slice(&frame.payload[2..14]);
                    }
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_KEYMAP, &[0]);
                self.push_frame(RACE_TYPE_IND, CMD_SET_KEYMAP, &[0, side]);
            }
            CMD_INIT_KEYMAP => {
                let side = frame.payload.first().copied().unwrap_or(0);
                if side == 0 {
                    self.state.keymap_left = DEFAULT_LEFT_KEYMAP;
                } else {
                    self.state.keymap_right = DEFAULT_RIGHT_KEYMAP;
                }
                self.push_frame(RACE_TYPE_RESP, CMD_INIT_KEYMAP, &[0]);
                self.push_frame(RACE_TYPE_IND, CMD_INIT_KEYMAP, &[0, side]);
            }
            CMD_SET_AUTO_PWROFF => {
                if frame.payload.len() >= 2 {
                    self.state.auto_power_off = (frame.payload[0], frame.payload[1]);
                }
                self.push_frame(RACE_TYPE_RESP, CMD_SET_AUTO_PWROFF, &[0]);
            }
            CMD_GET_SAFE_MAX_VOL => {
                self.push_frame(
                    RACE_TYPE_RESP,
                    CMD_GET_SAFE_MAX_VOL,
                    &[0, self.state.safe_max_volume],
                );
            }
            CMD_SET_SAFE_MAX_VOL => {
                self.state.safe_max_volume = frame.payload.first().copied().unwrap_or(100);
                self.push_frame(RACE_TYPE_RESP, CMD_SET_SAFE_MAX_VOL, &[0]);
            }
            CMD_SET_MULTI_POINT => {
                self.state.multipoint = frame.payload.first().copied().unwrap_or(0);
                self.push_frame(RACE_TYPE_RESP, CMD_SET_MULTI_POINT, &[0]);
            }
            CMD_SET_A2DP_OPTION => {
                self.state.connection_mode = frame.payload.first().copied().unwrap_or(1);
                self.push_frame(RACE_TYPE_RESP, CMD_SET_A2DP_OPTION, &[0]);
            }
            CMD_SET_LE_AUDIO => {
                self.state.le_audio = frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_LE_AUDIO, &[0]);
            }
            CMD_SET_SWITCH_WHILE_PLAYING => {
                self.state.switch_while_playing = frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_SWITCH_WHILE_PLAYING, &[0]);
            }
            CMD_SET_RINGTONE_WHILE_TALKING => {
                self.state.ringtone_while_talking =
                    frame.payload.first().copied().unwrap_or(0) != 0;
                self.push_frame(RACE_TYPE_RESP, CMD_SET_RINGTONE_WHILE_TALKING, &[0]);
            }
            CMD_GET_CODEC_INFO => {
                // LDAC 990 kbps
                self.push_frame(
                    RACE_TYPE_RESP,
                    CMD_GET_CODEC_INFO,
                    &[0, 6, 0, 0, 0x0F, 0x1B, 0x30],
                );
            }
            CMD_GET_CONNECTED_DEVICES => {
                let mut resp = vec![0, 1];
                let mut name = [0u8; 32];
                name[..11].copy_from_slice(b"Workstation");
                resp.extend_from_slice(&name);
                self.push_frame(RACE_TYPE_RESP, CMD_GET_CONNECTED_DEVICES, &resp);
            }
            CMD_GET_CRADLE_BATTERY => {
                self.push_frame(
                    RACE_TYPE_RESP,
                    CMD_GET_CRADLE_BATTERY,
                    &[0, self.state.battery_case],
                );
            }
            CMD_GET_CRADLE_VERSION => {
                let mut resp = vec![0];
                resp.extend_from_slice(self.state.fw_cradle.as_bytes());
                self.push_frame(RACE_TYPE_RESP, CMD_GET_CRADLE_VERSION, &resp);
            }
            CMD_CHECK_AGENT_CHANNEL => {
                self.push_frame(
                    RACE_TYPE_RESP,
                    CMD_CHECK_AGENT_CHANNEL,
                    &[0, u8::from(self.state.agent_is_right)],
                );
            }
            CMD_GET_CLIENT_EXISTENCE => {
                self.push_frame(
                    RACE_TYPE_RESP,
                    CMD_GET_CLIENT_EXISTENCE,
                    &[0, u8::from(self.state.partner_exists)],
                );
            }
            CMD_TWS_GET_BATTERY => {
                let role = frame.payload.first().copied().unwrap_or(0);
                let (agent, partner) = if self.state.agent_is_right {
                    (self.state.battery_right, self.state.battery_left)
                } else {
                    (self.state.battery_left, self.state.battery_right)
                };
                let pct = if role == 0 { agent } else { partner };
                self.push_frame(RACE_TYPE_RESP, CMD_TWS_GET_BATTERY, &[0]);
                self.push_frame(RACE_TYPE_IND, CMD_TWS_GET_BATTERY, &[0, role, pct]);
            }
            CMD_GET_FW_VERSION => {
                let role = frame.payload.first().copied().unwrap_or(0);
                let mut ind = {
                    let ver = match (self.state.agent_is_right, role) {
                        (true, 0) | (false, 1) => self.state.fw_right.as_bytes(),
                        _ => self.state.fw_left.as_bytes(),
                    };
                    let mut v = vec![0, role, u8::try_from(ver.len()).unwrap_or(0)];
                    v.extend_from_slice(ver);
                    v
                };
                self.push_frame(RACE_TYPE_RESP, CMD_GET_FW_VERSION, &[0]);
                self.push_frame(RACE_TYPE_IND, CMD_GET_FW_VERSION, &ind);
                ind.clear();
            }
            CMD_GET_LANG_REV => {
                let lr = frame.payload.first().copied().unwrap_or(0);
                let ind = {
                    let ver = self.state.voice_lang_ver.as_bytes();
                    let mut v = vec![
                        0,
                        lr,
                        self.state.voice_lang_code,
                        u8::try_from(ver.len()).unwrap_or(0),
                    ];
                    v.extend_from_slice(ver);
                    v
                };
                self.push_frame(RACE_TYPE_RESP, CMD_GET_LANG_REV, &[0]);
                self.push_frame(RACE_TYPE_IND, CMD_GET_LANG_REV, &ind);
            }
            CMD_FIND_ME => {
                if frame.payload.len() >= 3 {
                    self.state.last_find_me =
                        Some([frame.payload[0], frame.payload[1], frame.payload[2]]);
                }
                self.push_frame(RACE_TYPE_RESP, CMD_FIND_ME, &[0]);
            }
            other => {
                self.push_frame(RACE_TYPE_RESP, other, &[0]);
            }
        }
    }
}

impl ByteStream for FixtureRaceStream {
    fn read<'a>(&'a mut self, buf: &'a mut [u8]) -> BoxFuture<'a, Result<usize, TransportError>> {
        self.read_timeout(buf, Duration::from_secs(5))
    }

    fn read_timeout<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        Box::pin(async move {
            let n = buf.len().min(self.tx_queue.len());
            for slot in &mut buf[..n] {
                if let Some(byte) = self.tx_queue.pop_front() {
                    *slot = byte;
                }
            }
            Ok(n)
        })
    }

    fn write_all<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), TransportError>> {
        Box::pin(async move {
            self.rx_wire.extend_from_slice(data);
            while let Some(frame) = take_race_frame(&mut self.rx_wire) {
                self.handle_frame(&frame);
            }
            Ok(())
        })
    }

    fn flush(&mut self) -> BoxFuture<'_, Result<(), TransportError>> {
        Box::pin(async { Ok(()) })
    }
}
