//! Localized `v1.0` contract snapshot builder for the Technics `voice` section.

use open_audioctl_contract::{
    ChoicePresentation, ContractError, Control, ControlGroup, ControlPayload, ResolvedCatalog,
    SectionSnapshot,
};
use open_audioctl_technics::{VP_CONNECTED_MODES, VoiceSectionState, vp_connected_byte_to_str};

use crate::i18n::tr;

use super::opt;

/// Build the `voice` [`SectionSnapshot`] (calls, assistant, voice prompts, per-device announcements).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "assembles call voice controls, voice prompts, and per-device announcement choices"
)]
pub fn build_voice_section(
    device_id: &str,
    voice: &VoiceSectionState,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "voice");
    let dash = tr(view, "metric.unavailable")?;

    snap.groups.push(ControlGroup {
        id: "voice_calls".to_owned(),
        title: Some(tr(view, "group.voice_calls")?.to_owned()),
        controls: vec![
            Control {
                id: "voiceFocusAi".to_owned(),
                label: tr(view, "ctrl.voice_focus_ai.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.voice_focus_ai.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: voice.voice_focus_ai,
                },
            },
            Control {
                id: "callNoiseReduction".to_owned(),
                label: tr(view, "ctrl.call_nr.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: voice.call_noise_reduction.to_owned(),
                    presentation: ChoicePresentation::Segmented,
                    options: vec![
                        opt("normal", tr(view, "ctrl.call_nr.normal")?, None),
                        opt("high", tr(view, "ctrl.call_nr.high")?, None),
                    ],
                },
            },
            Control {
                id: "voiceAssistant".to_owned(),
                label: tr(view, "ctrl.voice_assistant.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: voice.voice_assistant.as_str().to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: vec![
                        opt("off", tr(view, "ctrl.voice_assistant.off")?, None),
                        opt("device", tr(view, "ctrl.voice_assistant.device")?, None),
                        opt("alexa", tr(view, "ctrl.voice_assistant.alexa")?, None),
                    ],
                },
            },
        ],
    });

    snap.groups.push(ControlGroup {
        id: "voice_prompts".to_owned(),
        title: Some(tr(view, "group.voice_prompts")?.to_owned()),
        controls: vec![
            Control {
                id: "vpVolume".to_owned(),
                label: tr(view, "ctrl.vp_volume.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Range {
                    value: i64::from(voice.vp_volume),
                    min: 1,
                    max: 15,
                    step: 1,
                    unit: None,
                    formatted_value: None,
                },
            },
            Control {
                id: "vpOutsideCtrl".to_owned(),
                label: tr(view, "ctrl.vp_outside_ctrl.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: voice.vp_outside_ctrl.to_owned(),
                    presentation: ChoicePresentation::Segmented,
                    options: vec![
                        opt("tone", tr(view, "ctrl.vp_outside_ctrl.tone")?, None),
                        opt("voice", tr(view, "ctrl.vp_outside_ctrl.voice")?, None),
                    ],
                },
            },
            Control {
                id: "voiceLanguage".to_owned(),
                label: tr(view, "ctrl.voice_language.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.voice_language.hint")?.to_owned()),
                writable: false,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Text {
                    value: voice.voice_lang.clone().unwrap_or_else(|| dash.to_owned()),
                    monospace: None,
                    url: None,
                },
            },
        ],
    });

    if !voice.vp_devices.is_empty() {
        let mut vp_opts = Vec::with_capacity(VP_CONNECTED_MODES.len());
        for &(_, key) in VP_CONNECTED_MODES {
            let k = format!("vp_conn.{key}");
            vp_opts.push(opt(key, tr(view, &k)?, None));
        }
        let prefix = tr(view, "ctrl.vp_connected.label_prefix")?;
        let controls = voice
            .vp_devices
            .iter()
            .map(|dev| Control {
                id: format!("vpConnected.{}", dev.mac_hex),
                label: format!("{prefix} {}", dev.name),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: vp_connected_byte_to_str(dev.announce).to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: vp_opts.clone(),
                },
            })
            .collect();
        snap.groups.push(ControlGroup {
            id: "vp_connected".to_owned(),
            title: Some(tr(view, "group.vp_connected")?.to_owned()),
            controls,
        });
    }

    Ok(snap)
}
