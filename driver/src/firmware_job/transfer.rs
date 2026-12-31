//! Background firmware and voice-pack download, verification, and FOTA transfer runners.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use open_audioctl_airoha::{FotaPhase, FotaSide};
use open_audioctl_driver_runtime::{CancelFlag, FirmwareJobState, read_bounded_regular_file};
use open_audioctl_technics::{
    FirmwareError, TechnicsDeviceIdentity, TechnicsSdmRelease, TechnicsVpPackage,
    download_and_verify_vp_package_blocking, download_sdm_firmware_blocking,
    fetch_sdm_release_blocking, flash_technics_firmware_image, flash_technics_voice_image,
};

use super::check::load_effective_sdm_config;
use super::{FirmwareController, MAX_FIRMWARE_IMAGE_BYTES, firmware_error_i18n_key};

impl FirmwareController {
    pub(super) async fn run_fixture_job(&self, label: &str, cancel: &CancelFlag) {
        let stages = [
            (FirmwareJobState::Verifying, 10u8),
            (FirmwareJobState::Preparing, 20),
            (FirmwareJobState::Erasing, 35),
            (FirmwareJobState::Transferring, 65),
            (FirmwareJobState::VerifyingDevice, 82),
            (FirmwareJobState::RoleSwitching, 88),
            (FirmwareJobState::Committing, 95),
            (FirmwareJobState::Rebooting, 98),
        ];
        for (state, pct) in stages {
            if cancel.is_cancelled() && state.is_cancellable() {
                self.progress.cancel();
                return;
            }
            self.progress
                .update(state, pct, state.as_str(), Some(label.to_owned()));
            self.clock.sleep(Duration::from_millis(15)).await;
        }
        self.cache.invalidate(&self.device_id);
        self.progress.complete(Some(label.to_owned()));
    }

    pub(super) async fn run_live_firmware_job(
        &self,
        identity: TechnicsDeviceIdentity,
        release: Option<TechnicsSdmRelease>,
        local_file: Option<String>,
        cancel: &CancelFlag,
    ) {
        let Some(rfcomm) = self.rfcomm.clone() else {
            eprintln!(
                "open-audioctl-driver-technics: firmware job failed: RFCOMM transport unavailable"
            );
            self.progress.fail("fw.error.transport");
            return;
        };

        let bytes_res = self
            .load_firmware_bytes(&identity, release, local_file, cancel)
            .await;

        let (bytes, active_rel) = match bytes_res {
            Ok(pair) => pair,
            Err(FirmwareError::Cancelled(_)) => {
                self.progress.cancel();
                return;
            }
            Err(err) => {
                eprintln!("open-audioctl-driver-technics: firmware preparation failed: {err}");
                self.progress.fail(firmware_error_i18n_key(&err));
                return;
            }
        };

        let progress_cb = self.progress.clone();
        let mut cb = move |upd: open_audioctl_airoha::FotaProgressUpdate| {
            let state = map_fota_phase(upd.phase);
            let side_tag = match upd.side {
                FotaSide::Left => "L",
                FotaSide::Right => "R",
                FotaSide::Single | _ => "TWS",
            };
            let detail = match (upd.done, upd.total) {
                (Some(d), Some(t)) => Some(format!("{side_tag} · {d}/{t}")),
                _ => Some(format!("{side_tag} · {}/2", upd.stage_index)),
            };
            progress_cb.update(state, upd.percent, state.as_str(), detail);
        };

        match flash_technics_firmware_image(
            &self.address,
            &identity,
            active_rel.as_ref(),
            &bytes,
            rfcomm,
            Arc::clone(&self.clock),
            cancel.as_atomic(),
            &mut cb,
        )
        .await
        {
            Ok(post_id) => {
                self.cache.invalidate(&self.device_id);
                let ver = post_id.fw_left.or(post_id.fw_right);
                self.progress.complete(ver);
            }
            Err(FirmwareError::Cancelled(_)) => self.progress.cancel(),
            Err(err) => {
                eprintln!("open-audioctl-driver-technics: firmware flash failed: {err}");
                self.progress.fail(firmware_error_i18n_key(&err));
            }
        }
    }

    async fn load_firmware_bytes(
        &self,
        identity: &TechnicsDeviceIdentity,
        release: Option<TechnicsSdmRelease>,
        local_file: Option<String>,
        cancel: &CancelFlag,
    ) -> Result<(Vec<u8>, Option<TechnicsSdmRelease>), FirmwareError> {
        if let Some(path) = local_file {
            return read_bounded_regular_file(Path::new(&path), MAX_FIRMWARE_IMAGE_BYTES)
                .await
                .map(|b| (b, None))
                .map_err(|e| {
                    FirmwareError::InvalidArgs(format!("failed reading local file: {e}"))
                });
        }

        let config_dir = self.config_dir.clone();
        let cli_proxy = self.cli_proxy.clone();
        let address = self.address.clone();
        let id_clone = identity.clone();
        let cancel_dl = cancel.clone();
        let progress = self.progress.clone();
        tokio::task::spawn_blocking(move || {
            let cfg = load_effective_sdm_config(&config_dir, cli_proxy.as_deref())?;
            let rel = match release {
                Some(r) => r,
                None => {
                    fetch_sdm_release_blocking(&address, &id_clone, &cfg, cancel_dl.as_atomic())?
                }
            };
            let bytes = download_sdm_firmware_blocking(
                &address,
                &id_clone,
                &cfg,
                &rel,
                cancel_dl.as_atomic(),
                |done, total| {
                    let pct = total.filter(|&t| t > 0).map_or(3u8, |t| {
                        1 + u8::try_from(done.saturating_mul(4) / t).unwrap_or(4)
                    });
                    progress.update(
                        FirmwareJobState::Downloading,
                        pct.min(5),
                        FirmwareJobState::Downloading.as_str(),
                        Some(format!("{} KB", done / 1024)),
                    );
                },
            )?;
            Ok((bytes, Some(rel)))
        })
        .await
        .unwrap_or_else(|e| Err(FirmwareError::Network(e.to_string())))
    }

    pub(super) async fn run_live_vp_job(
        &self,
        identity: TechnicsDeviceIdentity,
        pkg: TechnicsVpPackage,
        cancel: &CancelFlag,
    ) {
        let Some(rfcomm) = self.rfcomm.clone() else {
            eprintln!(
                "open-audioctl-driver-technics: voice pack job failed: RFCOMM transport unavailable"
            );
            self.progress.fail("fw.error.transport");
            return;
        };
        let config_dir = self.config_dir.clone();
        let cli_proxy = self.cli_proxy.clone();
        let address = self.address.clone();
        let id_clone = identity.clone();
        let pkg_clone = pkg.clone();
        let cancel_dl = cancel.clone();

        let bytes_res = tokio::task::spawn_blocking(move || {
            let cfg = load_effective_sdm_config(&config_dir, cli_proxy.as_deref())?;
            download_and_verify_vp_package_blocking(
                &address,
                &id_clone,
                &cfg,
                &pkg_clone,
                cancel_dl.as_atomic(),
                |_, _| {},
            )
        })
        .await
        .unwrap_or_else(|e| Err(FirmwareError::Network(e.to_string())));

        let bytes = match bytes_res {
            Ok(b) => b,
            Err(FirmwareError::Cancelled(_)) => {
                self.progress.cancel();
                return;
            }
            Err(err) => {
                eprintln!("open-audioctl-driver-technics: voice pack download failed: {err}");
                self.progress.fail(firmware_error_i18n_key(&err));
                return;
            }
        };

        let progress_cb = self.progress.clone();
        let cb_lang = pkg.code.clone();
        let mut cb = move |upd: open_audioctl_airoha::FotaProgressUpdate| {
            let state = map_fota_phase(upd.phase);
            progress_cb.update(state, upd.percent, state.as_str(), Some(cb_lang.clone()));
        };

        match flash_technics_voice_image(
            &self.address,
            &identity,
            &pkg.code,
            &bytes,
            rfcomm,
            Arc::clone(&self.clock),
            cancel.as_atomic(),
            &mut cb,
        )
        .await
        {
            Ok(post_id) => {
                self.cache.invalidate(&self.device_id);
                self.progress.complete(post_id.voice_lang);
            }
            Err(FirmwareError::Cancelled(_)) => self.progress.cancel(),
            Err(err) => {
                eprintln!("open-audioctl-driver-technics: voice pack flash failed: {err}");
                self.progress.fail(firmware_error_i18n_key(&err));
            }
        }
    }
}

const fn map_fota_phase(phase: FotaPhase) -> FirmwareJobState {
    match phase {
        FotaPhase::Erasing => FirmwareJobState::Erasing,
        FotaPhase::Transferring => FirmwareJobState::Transferring,
        FotaPhase::VerifyingDevice => FirmwareJobState::VerifyingDevice,
        FotaPhase::RoleSwitching => FirmwareJobState::RoleSwitching,
        FotaPhase::Committing => FirmwareJobState::Committing,
        FotaPhase::Rebooting => FirmwareJobState::Rebooting,
        FotaPhase::Preparing | _ => FirmwareJobState::Preparing,
    }
}
