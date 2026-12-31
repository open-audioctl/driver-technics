//! Localized `v1.0` overview, battery metrics, and `noise` section snapshot builders.

use open_audioctl_contract::{
    ChoicePresentation, ContractError, Control, ControlGroup, ControlPayload, DeviceDescriptor,
    DeviceSnapshot, Metric, MetricKind, MetricState, Notice, NoticeAction, NoticeCategory,
    ResolvedCatalog, SectionDescriptor, SectionSnapshot, Severity,
};
use open_audioctl_driver_runtime::FirmwareProgressSnapshot;
use open_audioctl_technics::{NoiseSectionState, TwsBatteryReading};

use crate::i18n::tr;

use super::opt;

/// Build localized L/R/Case battery [`Metric`] entries with `charging` properly set.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_battery_metrics(
    reading: &TwsBatteryReading,
    view: &ResolvedCatalog<'_>,
) -> Result<Vec<Metric>, ContractError> {
    let entries = [
        (
            "battery_left",
            "metric.left.short",
            "metric.left.label",
            reading.left,
        ),
        (
            "battery_right",
            "metric.right.short",
            "metric.right.label",
            reading.right,
        ),
        (
            "battery_case",
            "metric.case.short",
            "metric.case.label",
            reading.case,
        ),
    ];
    let mut out = Vec::with_capacity(3);
    for (id, short_key, label_key, pct) in entries {
        let short_label = tr(view, short_key)?.to_owned();
        let label = tr(view, label_key)?.to_owned();
        let (value_text, state, charging, tooltip) = if let Some(p) = pct {
            let val = format!("{p}%");
            let st = if p <= 20 {
                MetricState::Low
            } else {
                MetricState::Normal
            };
            let tip = tr(view, "metric.tooltip.live")?
                .replace("{label}", &label)
                .replace("{value}", &val);
            (val, st, Some(false), tip)
        } else {
            let val = tr(view, "metric.unavailable")?.to_owned();
            let tip = tr(view, "metric.tooltip.unavailable")?.replace("{label}", &label);
            (val, MetricState::Unavailable, None, tip)
        };
        out.push(Metric {
            id: id.to_owned(),
            kind: MetricKind::Battery,
            short_label,
            label,
            value_text,
            percent: pct,
            state,
            charging,
            tooltip,
        });
    }
    Ok(out)
}

/// Build the top-level [`DeviceSnapshot`] (`GetOverview`).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_overview(
    descriptor: &DeviceDescriptor,
    noise: &NoiseSectionState,
    update_available: bool,
    latest_version: Option<&str>,
    progress: &FirmwareProgressSnapshot,
    view: &ResolvedCatalog<'_>,
) -> Result<DeviceSnapshot, ContractError> {
    let mut snap = DeviceSnapshot::v1(view.locale_tag(), descriptor.clone());
    snap.connected = true;
    snap.writable = !progress.state.is_active();
    snap.primary_choice_id = Some("mode".to_owned());
    snap.metrics = build_battery_metrics(&noise.battery, view)?;
    snap.quick_controls = build_core_noise_controls(noise, view)?;

    if update_available && let Some(ver) = latest_version {
        snap.notices.push(Notice {
            id: "update_available".to_owned(),
            severity: Severity::Positive,
            category: Some(NoticeCategory::UpdateAvailable),
            text: tr(view, "fw.notice.update_available")?.replace("{version}", ver),
            actions: vec![NoticeAction::open_section(
                "firmware",
                tr(view, "fw.notice.open_firmware")?,
            )],
        });
    }
    if progress.state.is_active() {
        let stage_key = format!("fw.stage.{}", progress.stage_key);
        let stage_txt = view
            .get(&stage_key)
            .unwrap_or(tr(view, "fw.stage.preparing")?);
        snap.notices.push(Notice {
            id: "firmware_operation".to_owned(),
            severity: Severity::Info,
            category: Some(NoticeCategory::Operation),
            text: format!("{stage_txt} ({}%)", progress.percent),
            actions: vec![NoticeAction::open_section(
                "firmware",
                tr(view, "fw.notice.open_firmware")?,
            )],
        });
    }

    snap.sections = vec![
        SectionDescriptor {
            id: "noise".to_owned(),
            title: tr(view, "section.noise.title")?.to_owned(),
            subtitle: tr(view, "section.noise.subtitle")?.to_owned(),
            icon: "audio-volume-muted".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "eq".to_owned(),
            title: tr(view, "section.eq.title")?.to_owned(),
            subtitle: tr(view, "section.eq.subtitle")?.to_owned(),
            icon: "view-media-equalizer".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "controls".to_owned(),
            title: tr(view, "section.controls.title")?.to_owned(),
            subtitle: tr(view, "section.controls.subtitle")?.to_owned(),
            icon: "input-touchpad".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "voice".to_owned(),
            title: tr(view, "section.voice.title")?.to_owned(),
            subtitle: tr(view, "section.voice.subtitle")?.to_owned(),
            icon: "audio-input-microphone".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "device".to_owned(),
            title: tr(view, "section.device.title")?.to_owned(),
            subtitle: tr(view, "section.device.subtitle")?.to_owned(),
            icon: "preferences-system-bluetooth".to_owned(),
            badge: false,
            refresh_action_id: None,
        },
        SectionDescriptor {
            id: "firmware".to_owned(),
            title: tr(view, "section.firmware.title")?.to_owned(),
            subtitle: tr(view, "section.firmware.subtitle")?.to_owned(),
            icon: "system-software-update".to_owned(),
            badge: update_available,
            refresh_action_id: Some("check_firmware".to_owned()),
        },
    ];
    Ok(snap)
}

fn build_core_noise_controls(
    noise: &NoiseSectionState,
    view: &ResolvedCatalog<'_>,
) -> Result<Vec<Control>, ContractError> {
    let pct_unit = Some(tr(view, "unit.percent")?.to_owned());
    Ok(vec![
        Control {
            id: "mode".to_owned(),
            label: tr(view, "ctrl.mode.label")?.to_owned(),
            hint: None,
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Choice {
                value: noise.mode.as_str().to_owned(),
                presentation: ChoicePresentation::Segmented,
                options: vec![
                    opt(
                        "anc",
                        tr(view, "ctrl.mode.anc")?,
                        Some("audio-volume-muted"),
                    ),
                    opt(
                        "ambient",
                        tr(view, "ctrl.mode.ambient")?,
                        Some("audio-input-microphone"),
                    ),
                    opt("off", tr(view, "ctrl.mode.off")?, Some("audio-headphones")),
                ],
            },
        },
        Control {
            id: "adaptiveAnc".to_owned(),
            label: tr(view, "ctrl.adaptive_anc.label")?.to_owned(),
            hint: Some(tr(view, "ctrl.adaptive_anc.hint")?.to_owned()),
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Toggle {
                value: noise.adaptive_anc,
            },
        },
        Control {
            id: "ancLevel".to_owned(),
            label: tr(view, "ctrl.anc_level.label")?.to_owned(),
            hint: None,
            writable: !noise.adaptive_anc,
            disabled_reason: noise
                .adaptive_anc
                .then(|| tr(view, "ctrl.anc_level.disabled_adaptive").map(str::to_owned))
                .transpose()?,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Range {
                value: i64::from(noise.anc_level),
                min: 1,
                max: 100,
                step: 1,
                unit: pct_unit.clone(),
                formatted_value: Some(format!("{}%", noise.anc_level)),
            },
        },
        Control {
            id: "ambientLevel".to_owned(),
            label: tr(view, "ctrl.ambient_level.label")?.to_owned(),
            hint: None,
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Range {
                value: i64::from(noise.ambient_level),
                min: 1,
                max: 100,
                step: 1,
                unit: pct_unit,
                formatted_value: Some(format!("{}%", noise.ambient_level)),
            },
        },
        Control {
            id: "ambientMode".to_owned(),
            label: tr(view, "ctrl.ambient_mode.label")?.to_owned(),
            hint: Some(tr(view, "ctrl.ambient_mode.hint")?.to_owned()),
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Choice {
                value: noise.ambient_mode.as_str().to_owned(),
                presentation: ChoicePresentation::Dropdown,
                options: vec![
                    opt(
                        "transparent",
                        tr(view, "ctrl.ambient_mode.transparent")?,
                        None,
                    ),
                    opt("attention", tr(view, "ctrl.ambient_mode.attention")?, None),
                ],
            },
        },
    ])
}

/// Build the `noise` [`SectionSnapshot`].
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn build_noise_section(
    device_id: &str,
    noise: &NoiseSectionState,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "noise");
    let mut controls = build_core_noise_controls(noise, view)?;

    controls.push(Control {
        id: "ambientPauseMusic".to_owned(),
        label: tr(view, "ctrl.ambient_pause_music.label")?.to_owned(),
        hint: None,
        writable: true,
        disabled_reason: None,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Toggle {
            value: noise.ambient_pause_music,
        },
    });
    if let Some(adj) = noise.anc_adjust {
        controls.push(Control {
            id: "ancAdjust".to_owned(),
            label: tr(view, "ctrl.anc_adjust.label")?.to_owned(),
            hint: Some(tr(view, "ctrl.anc_adjust.hint")?.to_owned()),
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Range {
                value: i64::from(adj),
                min: -12,
                max: 8,
                step: 1,
                unit: Some(tr(view, "unit.half_db")?.to_owned()),
                formatted_value: None,
            },
        });
    }
    if let Some(mask) = noise.outside_toggle {
        controls.push(Control {
            id: "outsideToggle".to_owned(),
            label: tr(view, "ctrl.outside_toggle.label")?.to_owned(),
            hint: None,
            writable: true,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Choice {
                value: mask.as_str().to_owned(),
                presentation: ChoicePresentation::Dropdown,
                options: vec![
                    opt(
                        "anc_ambient",
                        tr(view, "ctrl.outside_toggle.anc_ambient")?,
                        None,
                    ),
                    opt("anc_off", tr(view, "ctrl.outside_toggle.anc_off")?, None),
                    opt(
                        "ambient_off",
                        tr(view, "ctrl.outside_toggle.ambient_off")?,
                        None,
                    ),
                    opt("all", tr(view, "ctrl.outside_toggle.all")?, None),
                ],
            },
        });
    }

    snap.groups.push(ControlGroup {
        id: "noise_mode".to_owned(),
        title: Some(tr(view, "group.noise_mode")?.to_owned()),
        controls,
    });
    Ok(snap)
}
