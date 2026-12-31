//! OS-agnostic Airoha/Panasonic RACE protocol, PEQ, touch keymap, and SDM Dual-TWS FOTA library
//! for Technics Bluetooth earbuds (`EAH-AZ100`).
//!
//! This crate depends only on `open-audioctl-contract`, `open-audioctl-transport`,
//! `open-audioctl-airoha`, and pure data/TLS crates — with zero Linux, `bluer`, `zbus`, `reqwest`,
//! or runtime dependencies.

pub mod firmware;
pub mod models;
pub mod protocol;

pub use firmware::sdm::{
    SDM_CHECK_HOST, SDM_CHECK_URL, SDM_CONFIG_FILENAME, SDM_DEFAULT_CA_FILENAME, SDM_DOWNLOAD_HOST,
    TechnicsRegion, TechnicsSdmConfig, TechnicsSdmRelease, compare_technics_versions,
    default_config_dir, fetch_sdm_release_blocking, format_sdm_user_agent, format_sdm_version,
    format_sdm_x_id, load_sdm_config_from_dir, parse_sdm_xml, parse_technics_version_int,
    sdm_headers, validate_sdm_download_url,
};
pub use firmware::sdm_http::{MAX_SDM_FIRMWARE_BYTES, MAX_SDM_RESPONSE_BYTES};
pub use firmware::vp::{
    SDM_VP_CHECK_URL, TechnicsVpPackage, VOICE_LANG_META, download_and_verify_vp_package_blocking,
    fetch_sdm_vp_packages_blocking, flash_technics_voice_image, format_sdm_vp_user_agent,
    parse_sdm_vp_xml, verify_vp_bytes, wait_for_vp_reboot_and_verify,
};
pub use firmware::{
    EarbudSide, FirmwareError, FlashBlockReason, MIN_COMMIT_BATTERY_PCT, MIN_FLASH_BATTERY_PCT,
    RELEASE_NOTES_URL_GLOBAL, RELEASE_NOTES_URL_JP, TechnicsUpdateAssessment, assess_update,
    download_sdm_firmware_blocking, flash_block_reason, flash_technics_firmware_image,
    verify_firmware_bytes, wait_for_reboot_and_verify,
};
pub use models::{
    AIROHA_BLE_NOTIFY_UUID, AIROHA_BLE_WRITE_UUID, AIROHA_SPP_UUID, EAH_AZ100, MODELS, ModelSpec,
    RFCOMM_RETRY_DELAYS_MS, TECHNICS_CUSTOM_UUID, TECHNICS_RFCOMM_CHANNEL, match_model,
    matches_device,
};
pub use protocol::commands::{
    ActiveCodecInfo, AmbientMode, DeviceColor, EQ_BAND_FREQS_HZ, EQ_PRESET_CODES, OutsideMode,
    OutsideToggleMask, TechnicsDeviceIdentity, TwsBatteryReading, VoiceAssistant,
    read_battery_live, read_device_identity, read_fw_version, read_fw_version_role,
    read_voice_language_opt,
};
pub use protocol::fixture::{FixtureDeviceState, FixtureRaceStream};
pub use protocol::keymap::{
    EarbudKeymap, GESTURE_SPECS, GestureGroup, GestureKind, GestureSpec, ResetKeymapTarget,
    SIDE_LEFT, SIDE_RIGHT, action_byte_to_key, action_key_to_byte, find_gesture_spec,
    parse_keymap_indication, read_earbud_keymap,
};
pub use protocol::other::{
    ControlsSectionState, DeviceSectionState, FindMeTarget, VP_CONNECTED_MODES, VoiceSectionState,
    VpConnectedDevice, parse_vp_connected_setting_id, parse_vp_settings, read_controls_state,
    read_device_state, read_voice_state, vp_connected_byte_to_str,
};
pub use protocol::peq::{
    CustomEqSlot, apply_and_save_custom_eq, build_peq_coef_payload, build_peq_realtime_payload,
    build_peq_ui_payload, generate_rate_words,
};
pub use protocol::read::{
    EqSectionState, NoiseDetail, NoiseSectionState, read_eq_state, read_noise_state,
};
pub use protocol::{
    BleGattByteStream, BleGattOpener, RaceSession, TechnicsError, connect_technics_stream,
    is_early_ble_fallback_error,
};
