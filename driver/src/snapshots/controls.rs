//! Localized `v1.0` contract snapshot builder for the Technics `controls` section.

use open_audioctl_contract::{
    ActionEmphasis, ChoicePresentation, ConfirmPrompt, ContractError, Control, ControlGroup,
    ControlPayload, ResolvedCatalog, SectionSnapshot, Severity,
};
use open_audioctl_technics::{
    ControlsSectionState, GESTURE_SPECS, GestureGroup, SIDE_LEFT, action_byte_to_key,
};

use crate::i18n::tr;

use super::opt;

/// Build the `controls` [`SectionSnapshot`] (wearing sensor, touch sensors, LED, Find Me, keymap).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "assembles wearing sensor, Find Me, reset_keymap, and all 4 earbud gesture groups"
)]
pub fn build_controls_section(
    device_id: &str,
    ctrl: &ControlsSectionState,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "controls");

    snap.groups.push(ControlGroup {
        id: "wearing_sensor".to_owned(),
        title: Some(tr(view, "group.wearing_sensor")?.to_owned()),
        controls: vec![
            Control {
                id: "wearingPause".to_owned(),
                label: tr(view, "ctrl.wearing_pause.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: ctrl.wearing_pause,
                },
            },
            Control {
                id: "wearingResume".to_owned(),
                label: tr(view, "ctrl.wearing_resume.label")?.to_owned(),
                hint: None,
                writable: ctrl.wearing_pause,
                disabled_reason: (!ctrl.wearing_pause)
                    .then(|| tr(view, "ctrl.wearing_resume.disabled_pause").map(str::to_owned))
                    .transpose()?,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: ctrl.wearing_resume,
                },
            },
            Control {
                id: "touchWhenOffEar".to_owned(),
                label: tr(view, "ctrl.touch_when_off_ear.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: ctrl.touch_when_off_ear,
                },
            },
        ],
    });

    let mut reset_opts = Vec::new();
    if ctrl.keymap_left.is_some() && ctrl.keymap_right.is_some() {
        reset_opts.push(opt("both", tr(view, "ctrl.reset_keymap.both")?, None));
    }
    if ctrl.keymap_left.is_some() {
        reset_opts.push(opt("left", tr(view, "ctrl.reset_keymap.left")?, None));
    }
    if ctrl.keymap_right.is_some() {
        reset_opts.push(opt("right", tr(view, "ctrl.reset_keymap.right")?, None));
    }
    let has_any_keymap = !reset_opts.is_empty();

    snap.groups.push(ControlGroup {
        id: "touch_general".to_owned(),
        title: Some(tr(view, "group.touch_general")?.to_owned()),
        controls: vec![
            Control {
                id: "touchSensors".to_owned(),
                label: tr(view, "ctrl.touch_sensors.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: ctrl.touch_sensors,
                },
            },
            Control {
                id: "ledFlash".to_owned(),
                label: tr(view, "ctrl.led_flash.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.led_flash.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: ctrl.led_flash,
                },
            },
            Control {
                id: "find_me".to_owned(),
                label: tr(view, "ctrl.find_me.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.find_me.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Action {
                    button_label: tr(view, "ctrl.find_me.button")?.to_owned(),
                    icon: Some("notifications".to_owned()),
                    emphasis: ActionEmphasis::Normal,
                    options: Some(vec![
                        opt("left", tr(view, "ctrl.find_me.left")?, None),
                        opt("right", tr(view, "ctrl.find_me.right")?, None),
                        opt("both", tr(view, "ctrl.find_me.both")?, None),
                        opt("stop", tr(view, "ctrl.find_me.stop")?, None),
                    ]),
                    accepts_local_file: None,
                },
            },
            Control {
                id: "reset_keymap".to_owned(),
                label: tr(view, "ctrl.reset_keymap.label")?.to_owned(),
                hint: None,
                writable: has_any_keymap,
                disabled_reason: (!has_any_keymap)
                    .then(|| tr(view, "ctrl.reset_keymap.disabled_none").map(str::to_owned))
                    .transpose()?,
                confirm: Some(ConfirmPrompt {
                    severity: Severity::Warning,
                    text: tr(view, "ctrl.reset_keymap.confirm.text")?.to_owned(),
                    confirm_label: tr(view, "ctrl.reset_keymap.confirm.ok")?.to_owned(),
                    cancel_label: tr(view, "ctrl.reset_keymap.confirm.cancel")?.to_owned(),
                }),
                expects_reconnect: None,
                payload: ControlPayload::Action {
                    button_label: tr(view, "ctrl.reset_keymap.button")?.to_owned(),
                    icon: Some("edit-undo".to_owned()),
                    emphasis: ActionEmphasis::Destructive,
                    options: has_any_keymap.then_some(reset_opts),
                    accepts_local_file: None,
                },
            },
        ],
    });

    for (group_id, title_key, kind_group) in [
        (
            "gestures_left",
            "group.gestures_left",
            GestureGroup::LeftMusic,
        ),
        (
            "gestures_right",
            "group.gestures_right",
            GestureGroup::RightMusic,
        ),
        (
            "call_gestures_left",
            "group.call_gestures_left",
            GestureGroup::LeftCall,
        ),
        (
            "call_gestures_right",
            "group.call_gestures_right",
            GestureGroup::RightCall,
        ),
    ] {
        let mut items = Vec::new();
        for spec in GESTURE_SPECS.iter().filter(|s| s.group == kind_group) {
            let km = if spec.side == SIDE_LEFT {
                ctrl.keymap_left
            } else {
                ctrl.keymap_right
            };
            let Some(km) = km else {
                continue;
            };
            let mut options = Vec::with_capacity(spec.kind.actions().len());
            for &(_, key) in spec.kind.actions() {
                let act_key = format!("gesture_act.{key}");
                options.push(opt(key, tr(view, &act_key)?, None));
            }
            let current = action_byte_to_key(km.raw[spec.offset], spec.kind);
            let label_key = format!("gesture.{}", spec.id);
            items.push(Control {
                id: spec.id.to_owned(),
                label: tr(view, &label_key)?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: current.to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options,
                },
            });
        }
        if !items.is_empty() {
            snap.groups.push(ControlGroup {
                id: group_id.to_owned(),
                title: Some(tr(view, title_key)?.to_owned()),
                controls: items,
            });
        }
    }

    Ok(snap)
}
