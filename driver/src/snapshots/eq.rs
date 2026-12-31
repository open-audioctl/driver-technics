//! Localized `v1.0` contract snapshot builder for the Technics `eq` section.

use open_audioctl_contract::{
    ChoicePresentation, ContractError, Control, ControlGroup, ControlPayload, CurveBand,
    ResolvedCatalog, SectionSnapshot,
};
use open_audioctl_technics::{EQ_BAND_FREQS_HZ, EQ_PRESET_CODES, EqSectionState};

use crate::i18n::tr;

use super::opt;

/// Build the `eq` [`SectionSnapshot`] (preset + 8-band curve writable only on `custom1..3` + effects).
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "assembles EQ preset, 8-band curve, and Dolby spatial/latency controls cleanly"
)]
pub fn build_eq_section(
    device_id: &str,
    eq: &EqSectionState,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "eq");
    let mut preset_opts = Vec::with_capacity(EQ_PRESET_CODES.len());
    for &(_, key) in EQ_PRESET_CODES {
        let i18n_key = format!("ctrl.eq_preset.{key}");
        preset_opts.push(opt(key, tr(view, &i18n_key)?, None));
    }

    let hz_unit = tr(view, "unit.hz")?;
    let khz_unit = tr(view, "unit.khz")?;
    let bands: Vec<CurveBand> = EQ_BAND_FREQS_HZ
        .iter()
        .zip(eq.bands.iter())
        .map(|(&hz, &gain)| {
            let (short_label, full_label) = if hz >= 1000 {
                if hz % 1000 == 0 {
                    let k = hz / 1000;
                    (format!("{k}k"), format!("{k} {khz_unit}"))
                } else {
                    let k = hz / 1000;
                    let frac = (hz % 1000) / 100;
                    (format!("{k}.{frac}k"), format!("{k}.{frac} {khz_unit}"))
                }
            } else {
                (hz.to_string(), format!("{hz} {hz_unit}"))
            };
            CurveBand {
                id: hz.to_string(),
                short_label,
                full_label,
                value: i64::from(gain),
            }
        })
        .collect();

    let curve_writable = eq.custom_slot.is_some();
    snap.groups.push(ControlGroup {
        id: "eq_main".to_owned(),
        title: Some(tr(view, "group.eq_main")?.to_owned()),
        controls: vec![
            Control {
                id: "eqPreset".to_owned(),
                label: tr(view, "ctrl.eq_preset.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: eq.preset.to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: preset_opts,
                },
            },
            Control {
                id: "eqCurve".to_owned(),
                label: tr(view, "ctrl.eq_curve.label")?.to_owned(),
                hint: None,
                writable: curve_writable,
                disabled_reason: (!curve_writable)
                    .then(|| tr(view, "ctrl.eq_curve.disabled_preset").map(str::to_owned))
                    .transpose()?,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Curve {
                    revision: eq.curve_revision(),
                    bands,
                    min: -10,
                    max: 10,
                    step: 1,
                    unit: tr(view, "unit.db")?.to_owned(),
                    extra_sliders: None,
                    apply_label: tr(view, "ctrl.eq_curve.apply")?.to_owned(),
                    cancel_label: tr(view, "ctrl.eq_curve.cancel")?.to_owned(),
                },
            },
        ],
    });

    snap.groups.push(ControlGroup {
        id: "sound_effects".to_owned(),
        title: Some(tr(view, "group.sound_effects")?.to_owned()),
        controls: vec![
            Control {
                id: "spatialAudio".to_owned(),
                label: tr(view, "ctrl.spatial_audio.label")?.to_owned(),
                hint: Some(tr(view, "ctrl.spatial_audio.hint")?.to_owned()),
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: eq.spatial_audio,
                },
            },
            Control {
                id: "headTracking".to_owned(),
                label: tr(view, "ctrl.head_tracking.label")?.to_owned(),
                hint: None,
                writable: eq.spatial_audio,
                disabled_reason: (!eq.spatial_audio)
                    .then(|| tr(view, "ctrl.head_tracking.disabled_spatial").map(str::to_owned))
                    .transpose()?,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Toggle {
                    value: eq.head_tracking,
                },
            },
            Control {
                id: "musicVideoBuffer".to_owned(),
                label: tr(view, "ctrl.music_video_buffer.label")?.to_owned(),
                hint: None,
                writable: true,
                disabled_reason: None,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Choice {
                    value: eq.music_video_buffer.to_owned(),
                    presentation: ChoicePresentation::Dropdown,
                    options: vec![
                        opt("auto", tr(view, "ctrl.music_video_buffer.auto")?, None),
                        opt("music", tr(view, "ctrl.music_video_buffer.music")?, None),
                        opt("video", tr(view, "ctrl.music_video_buffer.video")?, None),
                    ],
                },
            },
        ],
    });
    Ok(snap)
}
