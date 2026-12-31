//! Technics `EAH-AZ100` Airoha/Panasonic RACE command IDs and equalizer tables.

/// Query Technics hardware model ID (`0x00A0` = JP, `0x00A1` = Global).
pub const CMD_GET_MODEL_ID: u16 = 0x0000;
/// Query earbud housing color code.
pub const CMD_GET_COLOR: u16 = 0x0002;
/// Query auto power-off timer.
pub const CMD_GET_AUTO_PWROFF: u16 = 0x0006;
/// Set auto power-off timer.
pub const CMD_SET_AUTO_PWROFF: u16 = 0x0007;
/// Query voice assistant selection.
pub const CMD_GET_ASSISTANT: u16 = 0x0008;
/// Set voice assistant selection.
pub const CMD_SET_ASSISTANT: u16 = 0x0009;
/// Query outside sound control mode and ANC/ambient levels.
pub const CMD_GET_OUTSIDE_CTRL: u16 = 0x000A;
/// Set outside sound control mode and ANC/ambient levels.
pub const CMD_SET_OUTSIDE_CTRL: u16 = 0x000B;
/// Query Bluetooth A2DP connection mode (stability / quality / LDAC).
pub const CMD_GET_A2DP_OPTION: u16 = 0x0010;
/// Set Bluetooth A2DP connection mode.
pub const CMD_SET_A2DP_OPTION: u16 = 0x0011;
/// Query active Bluetooth codec and bitrate.
pub const CMD_GET_CODEC_INFO: u16 = 0x0012;
/// Query LED indicator blinking state.
pub const CMD_GET_LED_FLASH: u16 = 0x0013;
/// Set LED indicator blinking state.
pub const CMD_SET_LED_FLASH: u16 = 0x0014;
/// Query earbud touch-cycle outside sound bitmask.
pub const CMD_GET_OUTSIDE_TOGGLE: u16 = 0x0015;
/// Set earbud touch-cycle outside sound bitmask.
pub const CMD_SET_OUTSIDE_TOGGLE: u16 = 0x0016;
/// Query touch sensors enabled flag.
pub const CMD_GET_KEY_ENABLE: u16 = 0x0017;
/// Set touch sensors enabled flag.
pub const CMD_SET_KEY_ENABLE: u16 = 0x0018;
/// Query 12-byte touch gesture keymap (indication).
pub const CMD_GET_KEYMAP: u16 = 0x0019;
/// Write 12-byte touch gesture keymap (indication).
pub const CMD_SET_KEYMAP: u16 = 0x001A;
/// Reset earbud touch gesture keymap to factory defaults (indication).
pub const CMD_INIT_KEYMAP: u16 = 0x001B;
/// Query ambient sound mode (`transparent` / `attention`) and pause-music flag.
pub const CMD_GET_AMBIENT_MODE: u16 = 0x0021;
/// Set ambient sound mode and pause-music flag.
pub const CMD_SET_AMBIENT_MODE: u16 = 0x0022;
/// Query installed voice guidance language pack revision (indication).
pub const CMD_GET_LANG_REV: u16 = 0x0025;
/// Set Voice Focus AI (`JustMyVoice`) flag.
pub const CMD_SET_JUSTMYVOICE: u16 = 0x002D;
/// Query Voice Focus AI (`JustMyVoice`) flag.
pub const CMD_GET_JUSTMYVOICE: u16 = 0x002E;
/// Commit outside sound control changes to NVRAM.
pub const CMD_FIX_OUTSIDECTRL: u16 = 0x0030;
/// Query Multipoint mode (`off` / `two` / `three`).
pub const CMD_GET_MULTI_POINT: u16 = 0x0032;
/// Set Multipoint mode.
pub const CMD_SET_MULTI_POINT: u16 = 0x0033;
/// Query call microphone noise reduction level (`normal` / `high`).
pub const CMD_GET_NOISE_REDUCTION: u16 = 0x0034;
/// Set call microphone noise reduction level.
pub const CMD_SET_NOISE_REDUCTION: u16 = 0x0035;
/// Query ANC pre-adjustment calibration offset (`20..=40`, 32 = 0 dB).
pub const CMD_GET_NC_ADJUST: u16 = 0x0038;
/// Set ANC pre-adjustment calibration offset.
pub const CMD_SET_NC_ADJUST: u16 = 0x0039;
/// Query audio latency/buffer mode (`auto` / `music` / `video`).
pub const CMD_GET_MUSICVIDEO_BUFFER: u16 = 0x003A;
/// Set audio latency/buffer mode.
pub const CMD_SET_MUSICVIDEO_BUFFER: u16 = 0x003B;
/// Query charging cradle battery percentage.
pub const CMD_GET_CRADLE_BATTERY: u16 = 0x0040;
/// Query voice prompt volume, outside-ctrl mode, and per-device announcements.
pub const CMD_GET_VP_SETTINGS: u16 = 0x0043;
/// Set voice prompt volume (`1..=15`).
pub const CMD_SET_VP_VOLUME: u16 = 0x0044;
/// Set outside-ctrl announcement mode (`tone` / `voice`).
pub const CMD_SET_VP_OUTSIDE_CTRL: u16 = 0x0045;
/// Set per-device connection voice prompt announcement.
pub const CMD_SET_VP_CONNECTED: u16 = 0x0046;
/// Request voice prompt playback test.
pub const CMD_REQUEST_VP_PLAY: u16 = 0x0047;
/// Commit voice prompt settings to NVRAM.
pub const CMD_FIX_VP_SETTINGS: u16 = 0x0048;
/// Query connected Bluetooth host device names.
pub const CMD_GET_CONNECTED_DEVICES: u16 = 0x0049;
/// Query wearing sensor detection flags.
pub const CMD_GET_WEARING_DETECTION3: u16 = 0x004D;
/// Set wearing sensor detection flags.
pub const CMD_SET_WEARING_DETECTION3: u16 = 0x004E;
/// Query Multipoint switch-while-playing setting.
pub const CMD_GET_SWITCH_WHILE_PLAYING: u16 = 0x0055;
/// Set Multipoint switch-while-playing setting.
pub const CMD_SET_SWITCH_WHILE_PLAYING: u16 = 0x0056;
/// Query Multipoint ringtone-while-talking setting.
pub const CMD_GET_RINGTONE_WHILE_TALKING: u16 = 0x0057;
/// Set Multipoint ringtone-while-talking setting.
pub const CMD_SET_RINGTONE_WHILE_TALKING: u16 = 0x0058;
/// Query LE Audio (`LC3`) flag.
pub const CMD_GET_LE_AUDIO: u16 = 0x0059;
/// Set LE Audio (`LC3`) flag.
pub const CMD_SET_LE_AUDIO: u16 = 0x005A;
/// Query safe maximum volume cap (`25..=100`).
pub const CMD_GET_SAFE_MAX_VOL: u16 = 0x005C;
/// Set safe maximum volume cap.
pub const CMD_SET_SAFE_MAX_VOL: u16 = 0x005D;
/// Query charging cradle firmware version string.
pub const CMD_GET_CRADLE_VERSION: u16 = 0x0061;
/// Query Dolby spatial audio and head tracking flags.
pub const CMD_GET_SPATIAL_AUDIO: u16 = 0x0063;
/// Set Dolby spatial audio and head tracking flags.
pub const CMD_SET_SPATIAL_AUDIO: u16 = 0x0064;
/// Query adaptive ANC flag.
pub const CMD_GET_ADAPTIVE_ANC: u16 = 0x0067;
/// Set adaptive ANC flag.
pub const CMD_SET_ADAPTIVE_ANC: u16 = 0x0068;
/// Batched Panasonic `RACE_CUSTOMER_GET_ALL_DATA` query.
pub const CMD_GET_ALL_DATA: u16 = 0x00F0;

/// Set active Airoha PEQ preset group index.
pub const CMD_PEQ_SET_GRP_IDX: u16 = 0x0900;
/// Query active Airoha PEQ preset group index.
pub const CMD_PEQ_GET_GRP_IDX: u16 = 0x0901;
/// Read an Airoha `NVKey` entry.
pub const CMD_READ_NVKEY: u16 = 0x0A00;
/// Query whether AWS TWS partner earbud is connected.
pub const CMD_GET_CLIENT_EXISTENCE: u16 = 0x0CD3;
/// Query whether Agent earbud is Right (`1`) or Left (`0`).
pub const CMD_CHECK_AGENT_CHANNEL: u16 = 0x0CD4;
/// Query Agent (`0`) or Partner (`1`) battery percentage (indication).
pub const CMD_TWS_GET_BATTERY: u16 = 0x0CD6;
/// Query Agent (`0`) or Partner (`1`) firmware version (indication).
pub const CMD_GET_FW_VERSION: u16 = 0x1C07;
/// Query Find Me active state.
pub const CMD_FIND_ME_QUERY_STATE: u16 = 0x2C00;
/// Start or stop Find Me tone + LED flash.
pub const CMD_FIND_ME: u16 = 0x2C01;

/// Center frequencies (Hz) of the 8 user-facing `EAH-AZ100` equalizer bands.
pub const EQ_BAND_FREQS_HZ: [u32; 8] = [110, 250, 500, 1000, 2500, 4000, 8000, 12000];

/// Wire code -> stable contract option key for every `EAH-AZ100` EQ preset.
pub const EQ_PRESET_CODES: &[(u8, &str)] = &[
    (0, "direct"),
    (1, "bass"),
    (9, "super_bass"),
    (2, "vocal"),
    (4, "treble"),
    (5, "dynamic"),
    (3, "custom1"),
    (10, "custom2"),
    (11, "custom3"),
];
