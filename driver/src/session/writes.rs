//! Control write routing and action dispatch for [`TechnicsSession`].

use open_audioctl_contract::{
    ActionInput, ContractError, ContractErrorCode, Control, ControlValue, ResolvedCatalog,
    SectionSnapshot,
};
use open_audioctl_technics::protocol::write::{
    reset_keymap, write_adaptive_anc, write_ambient_level, write_ambient_pause_music,
    write_anc_adjust, write_anc_level, write_choice_by_id, write_eq_curve, write_find_me,
    write_safe_max_volume, write_simple_toggle, write_spatial_setting, write_voice_focus_ai,
    write_vp_volume, write_wearing_field,
};
use open_audioctl_technics::{EQ_BAND_FREQS_HZ, FindMeTarget, ResetKeymapTarget};

use super::{TechnicsSession, map_technics_error};
use crate::i18n;

impl TechnicsSession {
    pub(super) fn requires_confirmation(id: &str) -> bool {
        matches!(
            id,
            "connectionMode"
                | "leAudio"
                | "reset_keymap"
                | "install_firmware"
                | "install_voice_pack"
        )
    }

    pub(super) fn section_for_control(control_id: &str) -> Option<&'static str> {
        match control_id {
            "mode" | "adaptiveAnc" | "ancLevel" | "ambientLevel" | "ambientMode"
            | "ambientPauseMusic" | "ancAdjust" | "outsideToggle" => Some("noise"),
            "eqPreset" | "eqCurve" | "spatialAudio" | "headTracking" | "musicVideoBuffer" => {
                Some("eq")
            }
            "wearingPause" | "wearingResume" | "touchWhenOffEar" | "touchSensors" | "ledFlash"
            | "find_me" | "reset_keymap" => Some("controls"),
            "voiceFocusAi" | "callNoiseReduction" | "voiceAssistant" | "vpVolume"
            | "vpOutsideCtrl" | "voiceLanguage" => Some("voice"),
            "autoPowerOff"
            | "safeMaxVolume"
            | "multipoint"
            | "connectionMode"
            | "leAudio"
            | "switchWhilePlaying"
            | "ringtoneWhileTalking"
            | "activeCodec"
            | "connectedDevices"
            | "firmwareVersion"
            | "deviceColor" => Some("device"),
            "fw_check_status" | "fw_left" | "fw_right" | "fw_cradle" | "fw_voice_lang"
            | "fw_release_notes" | "check_firmware" | "install_firmware" | "install_voice_pack"
            | "firmware_progress" | "cancel_firmware" => Some("firmware"),
            other => {
                if open_audioctl_technics::find_gesture_spec(other).is_some() {
                    Some("controls")
                } else if open_audioctl_technics::parse_vp_connected_setting_id(other).is_some() {
                    Some("voice")
                } else {
                    None
                }
            }
        }
    }

    pub(super) fn find_control<'a>(snap: &'a SectionSnapshot, id: &str) -> Option<&'a Control> {
        snap.groups
            .iter()
            .flat_map(|g| g.controls.iter())
            .find(|c| c.id == id)
    }

    pub(super) async fn apply_control_write(
        &mut self,
        control_id: &str,
        value: ControlValue,
        view: &ResolvedCatalog<'_>,
    ) -> Result<(), ContractError> {
        let race = self.ensure_race(view).await?;
        let res = match (control_id, value) {
            ("adaptiveAnc", ControlValue::Bool(b)) => write_adaptive_anc(race, b).await,
            ("ambientPauseMusic", ControlValue::Bool(b)) => {
                write_ambient_pause_music(race, b).await
            }
            ("spatialAudio" | "headTracking", ControlValue::Bool(b)) => {
                write_spatial_setting(race, control_id, b).await
            }
            ("wearingPause" | "wearingResume" | "touchWhenOffEar", ControlValue::Bool(b)) => {
                write_wearing_field(race, control_id, b).await
            }
            ("voiceFocusAi", ControlValue::Bool(b)) => write_voice_focus_ai(race, b).await,
            (
                "leAudio"
                | "switchWhilePlaying"
                | "ringtoneWhileTalking"
                | "touchSensors"
                | "ledFlash",
                ControlValue::Bool(b),
            ) => write_simple_toggle(race, control_id, b).await,
            ("ancLevel", ControlValue::Integer(v)) => {
                let level = u8::try_from(v)
                    .map_err(|_| ContractError::invalid_args("ancLevel out of range"))?;
                write_anc_level(race, level).await
            }
            ("ambientLevel", ControlValue::Integer(v)) => {
                let level = u8::try_from(v)
                    .map_err(|_| ContractError::invalid_args("ambientLevel out of range"))?;
                write_ambient_level(race, level).await
            }
            ("ancAdjust", ControlValue::Integer(v)) => write_anc_adjust(race, v).await,
            ("vpVolume", ControlValue::Integer(v)) => {
                let vol = u8::try_from(v)
                    .map_err(|_| ContractError::invalid_args("vpVolume out of range"))?;
                write_vp_volume(race, vol).await
            }
            ("safeMaxVolume", ControlValue::Integer(v)) => {
                let vol = u8::try_from(v)
                    .map_err(|_| ContractError::invalid_args("safeMaxVolume out of range"))?;
                write_safe_max_volume(race, vol).await
            }
            (id, ControlValue::String(s)) => write_choice_by_id(race, id, &s).await,
            ("eqCurve", ControlValue::Curve(edit)) => {
                let mut gains = [0i32; 8];
                for (idx, &freq) in EQ_BAND_FREQS_HZ.iter().enumerate() {
                    let freq_str = freq.to_string();
                    let item = edit
                        .bands
                        .iter()
                        .find(|b| b.id == freq_str)
                        .ok_or_else(|| {
                            ContractError::invalid_args(format!("missing EQ band {freq_str}"))
                        })?;
                    gains[idx] = i32::try_from(item.value)
                        .map_err(|_| ContractError::invalid_args("EQ gain overflow"))?;
                }
                let slot = edit.revision.split(':').next();
                write_eq_curve(race, slot, &gains).await
            }
            _ => {
                return Err(ContractError::invalid_args(format!(
                    "unsupported control write for {control_id}"
                )));
            }
        };
        res.map_err(|err| map_technics_error(&err, view))
    }

    pub(super) async fn dispatch_action(
        &mut self,
        action_id: &str,
        args: ActionInput,
        view: &ResolvedCatalog<'_>,
    ) -> Result<(), ContractError> {
        match action_id {
            "find_me" => {
                let target_str = args.option.as_deref().unwrap_or("both");
                let target =
                    FindMeTarget::parse(target_str).map_err(|e| map_technics_error(&e, view))?;
                let race = self.ensure_race(view).await?;
                write_find_me(race, target)
                    .await
                    .map_err(|e| map_technics_error(&e, view))?;
            }
            "reset_keymap" => {
                let target_str = args.option.as_deref().unwrap_or("both");
                let target = ResetKeymapTarget::parse(target_str)
                    .map_err(|e| map_technics_error(&e, view))?;
                let race = self.ensure_race(view).await?;
                reset_keymap(race, target)
                    .await
                    .map_err(|e| map_technics_error(&e, view))?;
            }
            "check_firmware" => {
                let id = self.last_identity.clone().unwrap_or_default();
                let _ = self.fw.run_check(&id, true).await;
            }
            "install_firmware" => {
                let id = self.last_identity.clone().unwrap_or_default();
                let release = self
                    .fw
                    .validate_firmware_install(&id, args.local_file.as_deref(), view)
                    .await?;
                // Release active RFCOMM channel 21 only after all preconditions pass,
                // before spawning the background FOTA task.
                self.race = None;
                self.fw.spawn_firmware_install(id, release, args.local_file);
            }
            "install_voice_pack" => {
                let lang_code = args
                    .option
                    .ok_or_else(|| ContractError::invalid_args("missing language option"))?;
                let id = self.last_identity.clone().unwrap_or_default();
                let pkg = self.fw.validate_voice_pack_install(&id, &lang_code, view)?;
                // Release active RFCOMM channel 21 only after all preconditions pass,
                // before spawning the background FOTA task.
                self.race = None;
                self.fw.spawn_voice_pack_install(id, pkg);
            }
            _ => {
                return Err(ContractError::new(
                    ContractErrorCode::UnknownControl,
                    i18n::tr(view, "error.unknown_control")?,
                ));
            }
        }
        Ok(())
    }
}
