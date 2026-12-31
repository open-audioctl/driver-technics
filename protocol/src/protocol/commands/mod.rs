//! Technics `EAH-AZ100` Airoha/Panasonic RACE command IDs, enums, parsers, and identity queries.

pub mod ids;
pub mod parsers;
pub mod queries;
pub mod types;

pub use ids::{
    CMD_CHECK_AGENT_CHANNEL, CMD_FIND_ME, CMD_FIND_ME_QUERY_STATE, CMD_FIX_OUTSIDECTRL,
    CMD_FIX_VP_SETTINGS, CMD_GET_A2DP_OPTION, CMD_GET_ADAPTIVE_ANC, CMD_GET_ALL_DATA,
    CMD_GET_AMBIENT_MODE, CMD_GET_ASSISTANT, CMD_GET_AUTO_PWROFF, CMD_GET_CLIENT_EXISTENCE,
    CMD_GET_CODEC_INFO, CMD_GET_COLOR, CMD_GET_CONNECTED_DEVICES, CMD_GET_CRADLE_BATTERY,
    CMD_GET_CRADLE_VERSION, CMD_GET_FW_VERSION, CMD_GET_JUSTMYVOICE, CMD_GET_KEY_ENABLE,
    CMD_GET_KEYMAP, CMD_GET_LANG_REV, CMD_GET_LE_AUDIO, CMD_GET_LED_FLASH, CMD_GET_MODEL_ID,
    CMD_GET_MULTI_POINT, CMD_GET_MUSICVIDEO_BUFFER, CMD_GET_NC_ADJUST, CMD_GET_NOISE_REDUCTION,
    CMD_GET_OUTSIDE_CTRL, CMD_GET_OUTSIDE_TOGGLE, CMD_GET_RINGTONE_WHILE_TALKING,
    CMD_GET_SAFE_MAX_VOL, CMD_GET_SPATIAL_AUDIO, CMD_GET_SWITCH_WHILE_PLAYING, CMD_GET_VP_SETTINGS,
    CMD_GET_WEARING_DETECTION3, CMD_INIT_KEYMAP, CMD_PEQ_GET_GRP_IDX, CMD_PEQ_SET_GRP_IDX,
    CMD_READ_NVKEY, CMD_REQUEST_VP_PLAY, CMD_SET_A2DP_OPTION, CMD_SET_ADAPTIVE_ANC,
    CMD_SET_AMBIENT_MODE, CMD_SET_ASSISTANT, CMD_SET_AUTO_PWROFF, CMD_SET_JUSTMYVOICE,
    CMD_SET_KEY_ENABLE, CMD_SET_KEYMAP, CMD_SET_LE_AUDIO, CMD_SET_LED_FLASH, CMD_SET_MULTI_POINT,
    CMD_SET_MUSICVIDEO_BUFFER, CMD_SET_NC_ADJUST, CMD_SET_NOISE_REDUCTION, CMD_SET_OUTSIDE_CTRL,
    CMD_SET_OUTSIDE_TOGGLE, CMD_SET_RINGTONE_WHILE_TALKING, CMD_SET_SAFE_MAX_VOL,
    CMD_SET_SPATIAL_AUDIO, CMD_SET_SWITCH_WHILE_PLAYING, CMD_SET_VP_CONNECTED,
    CMD_SET_VP_OUTSIDE_CTRL, CMD_SET_VP_VOLUME, CMD_SET_WEARING_DETECTION3, CMD_TWS_GET_BATTERY,
    EQ_BAND_FREQS_HZ, EQ_PRESET_CODES,
};
pub use parsers::{
    assistant_byte_to_str, check_ok, data_byte, data_flag, mode_byte_to_str, parse_ambient_mode,
    parse_auto_power_off, parse_codec_info, parse_connected_devices, parse_fw_version_indication,
    parse_get_all_data, parse_lang_rev_indication, parse_outside_ctrl, parse_peq_ui_bands,
    str_to_assistant_byte, str_to_mode_byte, str_to_toggle_mask, toggle_mask_to_str,
};
pub use queries::{
    query_all_data, read_battery_live, read_device_identity, read_fw_version, read_fw_version_role,
    read_voice_language_opt,
};
pub use types::{
    ActiveCodecInfo, AmbientMode, DeviceColor, OutsideMode, OutsideToggleMask,
    TechnicsDeviceIdentity, TwsBatteryReading, VoiceAssistant,
};
