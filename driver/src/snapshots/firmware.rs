//! Localized `v1.0` contract snapshot builder for the Technics `firmware` section.

use open_audioctl_contract::{
    ActionEmphasis, ChoiceOption, ConfirmPrompt, ContractError, Control, ControlGroup,
    ControlPayload, Notice, NoticeCategory, ResolvedCatalog, SectionSnapshot, Severity,
};
use open_audioctl_driver_runtime::FirmwareProgressSnapshot;
use open_audioctl_technics::{TechnicsUpdateAssessment, VOICE_LANG_META};

use crate::firmware_job::{CheckErrorKind, format_block_reason};
use crate::i18n::tr;

/// Build the `firmware` [`SectionSnapshot`] with SEPARATE groups and SEPARATE actions for
/// earbud firmware flashing (`install_firmware`) and voice-pack language installation
/// (`install_voice_pack`), plus read-only `Progress` (carrying `cancel_action_id` when cancellable).
///
/// # Errors
///
/// Returns [`ContractError`] if any required i18n key is missing.
#[expect(
    clippy::too_many_lines,
    reason = "assembles the complete v1 firmware section with separate firmware, voice-pack, and progress groups"
)]
pub fn build_firmware_section(
    device_id: &str,
    assessment: &TechnicsUpdateAssessment,
    check_error: Option<&CheckErrorKind>,
    progress: &FirmwareProgressSnapshot,
    view: &ResolvedCatalog<'_>,
) -> Result<SectionSnapshot, ContractError> {
    let mut snap = SectionSnapshot::v1(view.locale_tag(), device_id, "firmware");
    let dash = tr(view, "metric.unavailable")?;

    // Section-level notices
    if let Some(err_kind) = check_error {
        let text = match err_kind {
            CheckErrorKind::ConfigMissing => tr(view, "fw.notice.config_missing")?.to_owned(),
            CheckErrorKind::Failed(error_key) => {
                let reason = view.get(error_key).unwrap_or(tr(view, "fw.error.failed")?);
                tr(view, "fw.notice.check_failed")?.replace("{reason}", reason)
            }
        };
        snap.notices.push(Notice {
            id: "sdm_check_notice".to_owned(),
            severity: Severity::Warning,
            category: None,
            text,
            actions: Vec::new(),
        });
    }
    if assessment.partner_behind_agent {
        snap.notices.push(Notice {
            id: "lr_mismatch".to_owned(),
            severity: Severity::Warning,
            category: None,
            text: tr(view, "fw.notice.lr_mismatch")?.to_owned(),
            actions: Vec::new(),
        });
    }
    if assessment.update_available
        && let Some(ver) = assessment.latest_display.as_deref()
    {
        snap.notices.push(Notice {
            id: "update_available".to_owned(),
            severity: Severity::Positive,
            category: Some(NoticeCategory::UpdateAvailable),
            text: tr(view, "fw.notice.update_available")?.replace("{version}", ver),
            actions: Vec::new(),
        });
    }

    let job_active = progress.state.is_active();
    let block_reason = if job_active {
        Some(tr(view, "fw.block.busy")?.to_owned())
    } else if let Some(b) = assessment.flash_block_reason {
        Some(format_block_reason(b, view)?)
    } else {
        None
    };

    let status_text = match (&assessment.latest_display, assessment.update_available) {
        (Some(ver), true) => tr(view, "fw.status.update_available")?.replace("{version}", ver),
        (Some(ver), false) => tr(view, "fw.status.up_to_date")?.replace("{version}", ver),
        (None, _) => tr(view, "fw.status.not_checked")?.to_owned(),
    };

    // Group 1: Installed Versions & Check
    let status_group = ControlGroup {
        id: "firmware_status".to_owned(),
        title: Some(tr(view, "group.firmware_status")?.to_owned()),
        controls: vec![
            text_ctrl(
                "fw_check_status",
                tr(view, "fw.status.label")?,
                status_text,
                None,
                false,
                None,
            ),
            text_ctrl(
                "fw_left",
                tr(view, "fw.left.label")?,
                assessment
                    .identity
                    .fw_left
                    .clone()
                    .unwrap_or_else(|| dash.to_owned()),
                None,
                true,
                None,
            ),
            text_ctrl(
                "fw_right",
                tr(view, "fw.right.label")?,
                assessment
                    .identity
                    .fw_right
                    .clone()
                    .unwrap_or_else(|| dash.to_owned()),
                None,
                true,
                None,
            ),
            text_ctrl(
                "fw_cradle",
                tr(view, "fw.cradle.label")?,
                assessment
                    .identity
                    .cradle_fw
                    .clone()
                    .unwrap_or_else(|| dash.to_owned()),
                Some(tr(view, "fw.cradle.hint")?.to_owned()),
                true,
                None,
            ),
            text_ctrl(
                "fw_voice_lang",
                tr(view, "fw.voice_lang.label")?,
                assessment
                    .identity
                    .voice_lang
                    .clone()
                    .unwrap_or_else(|| dash.to_owned()),
                None,
                true,
                None,
            ),
            text_ctrl(
                "fw_release_notes",
                tr(view, "fw.release_notes.label")?,
                tr(view, "fw.release_notes.link")?.to_owned(),
                None,
                false,
                Some(assessment.release_notes_url.to_owned()),
            ),
            Control {
                id: "check_firmware".to_owned(),
                label: tr(view, "fw.check.label")?.to_owned(),
                hint: None,
                writable: !job_active,
                disabled_reason: job_active
                    .then(|| tr(view, "fw.check.disabled_busy").map(str::to_owned))
                    .transpose()?,
                confirm: None,
                expects_reconnect: None,
                payload: ControlPayload::Action {
                    button_label: tr(view, "fw.check.button")?.to_owned(),
                    icon: Some("view-refresh".to_owned()),
                    emphasis: ActionEmphasis::Normal,
                    options: None,
                    accepts_local_file: None,
                },
            },
        ],
    };

    // Group 2: Earbud Firmware Pair Update (SEPARATE group & Action, accepts local file)
    let fw_update_group = ControlGroup {
        id: "firmware_update".to_owned(),
        title: Some(tr(view, "group.firmware_update")?.to_owned()),
        controls: vec![Control {
            id: "install_firmware".to_owned(),
            label: tr(view, "fw.install.label")?.to_owned(),
            hint: Some(tr(view, "fw.install.hint")?.to_owned()),
            writable: block_reason.is_none(),
            disabled_reason: block_reason.clone(),
            confirm: Some(ConfirmPrompt {
                severity: Severity::Warning,
                text: tr(view, "fw.install.confirm.text")?.to_owned(),
                confirm_label: tr(view, "fw.install.confirm.ok")?.to_owned(),
                cancel_label: tr(view, "fw.install.confirm.cancel")?.to_owned(),
            }),
            expects_reconnect: Some(true),
            payload: ControlPayload::Action {
                button_label: tr(view, "fw.install.button")?.to_owned(),
                icon: Some("system-software-update".to_owned()),
                emphasis: if assessment.update_available {
                    ActionEmphasis::Primary
                } else {
                    ActionEmphasis::Normal
                },
                options: None,
                accepts_local_file: Some(true),
            },
        }],
    };

    // Group 3: Voice Prompt Language Update (SEPARATE group & Action, plain language codes, CJK+English labels)
    let has_vp_catalog = !assessment.vp_packages.is_empty();
    let vp_options: Vec<ChoiceOption> = if has_vp_catalog {
        assessment
            .vp_packages
            .iter()
            .map(|pkg| {
                let hint = pkg
                    .size
                    .map(|s| format!("VG-AZ100 {} · ~{} KB", pkg.version, s / 1024));
                ChoiceOption {
                    value: pkg.code.clone(),
                    label: pkg.label.clone(),
                    hint,
                    icon: None,
                    confirm: None,
                }
            })
            .collect()
    } else {
        VOICE_LANG_META
            .iter()
            .map(|(code, label)| ChoiceOption {
                value: (*code).to_owned(),
                label: (*label).to_owned(),
                hint: None,
                icon: None,
                confirm: None,
            })
            .collect()
    };

    let vp_disabled = block_reason.or_else(|| {
        (!has_vp_catalog)
            .then(|| {
                tr(view, "fw.vp.disabled_no_catalog")
                    .ok()
                    .map(str::to_owned)
            })
            .flatten()
    });
    let vp_update_group = ControlGroup {
        id: "voice_pack_update".to_owned(),
        title: Some(tr(view, "group.voice_pack_update")?.to_owned()),
        controls: vec![Control {
            id: "install_voice_pack".to_owned(),
            label: tr(view, "fw.vp.label")?.to_owned(),
            hint: Some(tr(view, "fw.vp.hint")?.to_owned()),
            writable: vp_disabled.is_none(),
            disabled_reason: vp_disabled,
            confirm: Some(ConfirmPrompt {
                severity: Severity::Warning,
                text: tr(view, "fw.vp.confirm.text")?.to_owned(),
                confirm_label: tr(view, "fw.vp.confirm.ok")?.to_owned(),
                cancel_label: tr(view, "fw.vp.confirm.cancel")?.to_owned(),
            }),
            expects_reconnect: Some(true),
            payload: ControlPayload::Action {
                button_label: tr(view, "fw.vp.button")?.to_owned(),
                icon: Some("preferences-desktop-locale".to_owned()),
                emphasis: ActionEmphasis::Normal,
                options: Some(vp_options),
                accepts_local_file: None,
            },
        }],
    };

    // Group 4: Operation Progress
    let stage_key = format!("fw.stage.{}", progress.stage_key);
    let step_text = view
        .get(&stage_key)
        .unwrap_or(tr(view, "fw.stage.idle")?)
        .to_owned();
    let cancel_action_id = progress.cancellable.then(|| "cancel_firmware".to_owned());
    let cancel_label = progress
        .cancellable
        .then(|| tr(view, "fw.progress.cancel.button").map(str::to_owned))
        .transpose()?;
    let localized_error = match progress.error.as_deref() {
        Some(key) => Some(
            view.get(key)
                .unwrap_or(tr(view, "fw.error.failed")?)
                .to_owned(),
        ),
        None => None,
    };

    let progress_group = ControlGroup {
        id: "firmware_progress_group".to_owned(),
        title: Some(tr(view, "group.firmware_progress")?.to_owned()),
        controls: vec![Control {
            id: "firmware_progress".to_owned(),
            label: tr(view, "fw.progress.label")?.to_owned(),
            hint: None,
            writable: false,
            disabled_reason: None,
            confirm: None,
            expects_reconnect: None,
            payload: ControlPayload::Progress {
                state: progress.state.to_progress_state(),
                stage_title: None,
                step_text,
                percent: progress.percent,
                detail: progress.detail.clone(),
                cancellable: progress.cancellable,
                cancel_action_id,
                cancel_label,
                error: localized_error,
            },
        }],
    };

    snap.groups = vec![
        status_group,
        fw_update_group,
        vp_update_group,
        progress_group,
    ];
    Ok(snap)
}

fn text_ctrl(
    id: &str,
    label: &str,
    value: String,
    hint: Option<String>,
    monospace: bool,
    url: Option<String>,
) -> Control {
    Control {
        id: id.to_owned(),
        label: label.to_owned(),
        hint,
        writable: false,
        disabled_reason: None,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Text {
            value,
            monospace: monospace.then_some(true),
            url,
        },
    }
}
