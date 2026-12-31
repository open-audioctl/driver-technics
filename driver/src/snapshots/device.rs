//! Localized `v1.0` contract snapshot builder for the Technics `device` section.

use open_audioctl_contract::{
    ChoicePresentation, ConfirmPrompt, ContractError, Control, ControlGroup, ControlPayload,
    ResolvedCatalog, SectionSnapshot, Severity,
};
use open_audioctl_technics::{ActiveCodecInfo, DeviceSectionState};

use crate::i18n::tr;

use super::{opt, read_only_text};

/// Build the `device` [`SectionSnapshot`] (power/safety, multipoint/codec, device info).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "assembles power, Bluetooth connection, and read-only device info groups"
)]
pub fn build_device_section(
    device_id: &str,
    dev: &DeviceSectionState,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "device");
    let pct_unit = Some(tr(view, "unit.percent")?.to_owned());
    let dash = tr(view, "metric.unavailable")?;

    snap.groups.push(ControlGroup {
        id: "power_safety".to_owned(),
        title: Some(tr(view, "group.power_safety")?.to_owned()),
        controls: vec![
            Control {
                id: "autoPowerOff".to_owned(),
                label: tr(view, "ctrl.auto_power_off.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: dev.auto_power_off.to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: vec![
                        opt("off", tr(view, "ctrl.auto_power_off.off")?, None),
                        opt("5", tr(view, "ctrl.auto_power_off.5")?, None),
                        opt("10", tr(view, "ctrl.auto_power_off.10")?, None),
                        opt("30", tr(view, "ctrl.auto_power_off.30")?, None),
                        opt("60", tr(view, "ctrl.auto_power_off.60")?, None),
                    ],
                },
            },
            Control {
                id: "safeMaxVolume".to_owned(),
                label: tr(view, "ctrl.safe_max_volume.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.safe_max_volume.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Range {
                    value: i64::from(dev.safe_max_volume),
                    min: 25,
                    max: 100,
                    step: 5,
                    unit: pct_unit,
                    formatted_value: Some(format!("{}%", dev.safe_max_volume)),
                },
            },
        ],
    });

    let mp_enabled = dev.multipoint != "off";
    let mp_disabled = (!mp_enabled)
        .then(|| tr(view, "ctrl.multipoint_dep.disabled").map(str::to_owned))
        .transpose()?;

    snap.groups.push(ControlGroup {
        id: "connection".to_owned(),
        title: Some(tr(view, "group.connection")?.to_owned()),
        controls: vec![
            Control {
                id: "multipoint".to_owned(),
                label: tr(view, "ctrl.multipoint.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.multipoint.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: Some(true),
                payload: ControlPayload::Choice {
                    value: dev.multipoint.to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: vec![
                        opt("off", tr(view, "ctrl.multipoint.off")?, None),
                        opt("two", tr(view, "ctrl.multipoint.two")?, None),
                        opt("three", tr(view, "ctrl.multipoint.three")?, None),
                    ],
                },
            },
            Control {
                id: "connectionMode".to_owned(),
                label: tr(view, "ctrl.connection_mode.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.connection_mode.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: Some(ConfirmPrompt {
                    severity: Severity::Warning,
                    text: tr(view, "ctrl.connection_mode.confirm.text")?.to_owned(),
                    confirm_label: tr(view, "ctrl.connection_mode.confirm.ok")?.to_owned(),
                    cancel_label: tr(view, "ctrl.connection_mode.confirm.cancel")?.to_owned(),
                }),
                expects_reconnect: Some(true),
                payload: ControlPayload::Choice {
                    value: dev.connection_mode.to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: vec![
                        opt(
                            "connection",
                            tr(view, "ctrl.connection_mode.connection")?,
                            None,
                        ),
                        opt("quality", tr(view, "ctrl.connection_mode.quality")?, None),
                        opt("ldac", tr(view, "ctrl.connection_mode.ldac")?, None),
                    ],
                },
            },
            Control {
                id: "leAudio".to_owned(),
                label: tr(view, "ctrl.le_audio.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.le_audio.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: Some(ConfirmPrompt {
                    severity: Severity::Warning,
                    text: tr(view, "ctrl.le_audio.confirm.text")?.to_owned(),
                    confirm_label: tr(view, "ctrl.le_audio.confirm.ok")?.to_owned(),
                    cancel_label: tr(view, "ctrl.le_audio.confirm.cancel")?.to_owned(),
                }),
                expects_reconnect: Some(true),
                payload: ControlPayload::Toggle {
                    value: dev.le_audio,
                },
            },
            Control {
                id: "switchWhilePlaying".to_owned(),
                label: tr(view, "ctrl.switch_while_playing.label")?.to_owned(),
                hint: None,
                writable: mp_enabled,
                disabled_reason: mp_disabled.clone(),
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: dev.switch_while_playing,
                },
            },
            Control {
                id: "ringtoneWhileTalking".to_owned(),
                label: tr(view, "ctrl.ringtone_while_talking.label")?.to_owned(),
                hint: None,
                writable: mp_enabled,
                disabled_reason: mp_disabled,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: dev.ringtone_while_talking,
                },
            },
        ],
    });

    let codec_text = match &dev.active_codec {
        ActiveCodecInfo::Idle => tr(view, "ctrl.active_codec.idle")?.to_owned(),
        ActiveCodecInfo::Known {
            name,
            kbps: Some(k),
        } => {
            format!("{name} ({k} {})", tr(view, "unit.kbps")?)
        }
        ActiveCodecInfo::Known { name, kbps: None } => (*name).to_owned(),
        ActiveCodecInfo::Unknown(code) => {
            format!("{} (0x{code:02x})", tr(view, "ctrl.active_codec.unknown")?)
        }
        ActiveCodecInfo::Unavailable => dash.to_owned(),
    };
    let connected_text = if dev.connected_devices.is_empty() {
        dash.to_owned()
    } else {
        dev.connected_devices.join(" · ")
    };
    let fw_text = match (dev.fw_buds.as_deref(), dev.fw_cradle.as_deref()) {
        (Some(b), Some(c)) => format!(
            "{} {b} · {} {c}",
            tr(view, "ctrl.firmware_version.buds")?,
            tr(view, "ctrl.firmware_version.case")?
        ),
        (Some(b), None) => format!("{} {b}", tr(view, "ctrl.firmware_version.buds")?),
        (None, Some(c)) => format!("{} {c}", tr(view, "ctrl.firmware_version.case")?),
        (None, None) => dash.to_owned(),
    };

    snap.groups.push(ControlGroup {
        id: "device_info".to_owned(),
        title: Some(tr(view, "group.device_info")?.to_owned()),
        controls: vec![
            read_only_text(
                "activeCodec",
                tr(view, "ctrl.active_codec.label")?,
                codec_text,
                false,
            ),
            read_only_text(
                "connectedDevices",
                tr(view, "ctrl.connected_devices.label")?,
                connected_text,
                false,
            ),
            read_only_text(
                "firmwareVersion",
                tr(view, "ctrl.firmware_version.label")?,
                fw_text,
                true,
            ),
            read_only_text(
                "deviceColor",
                tr(view, "ctrl.device_color.label")?,
                tr(view, dev.color.i18n_key())?.to_owned(),
                false,
            ),
        ],
    });

    Ok(snap)
}
