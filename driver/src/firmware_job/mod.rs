//! Background firmware and voice-pack update orchestration, caching, and fixture simulation.

mod check;
mod transfer;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use open_audioctl_contract::{ContractError, ContractErrorCode, EventSink, ResolvedCatalog};
use open_audioctl_driver_runtime::{
    ActiveJobTracker, CancelFlag, FirmwareCheckCache, FirmwareJobState, FirmwareProgressSnapshot,
    ProgressSink,
};
use open_audioctl_technics::{
    FirmwareError, MAX_SDM_FIRMWARE_BYTES, TechnicsDeviceIdentity, TechnicsSdmRelease,
    TechnicsUpdateAssessment, TechnicsVpPackage, assess_update, default_config_dir,
    load_sdm_config_from_dir,
};
use open_audioctl_transport::{Clock, RfcommConnector};

use crate::i18n::tr;

/// Maximum allowed size of a local firmware image read from disk (`32 MiB`).
pub const MAX_FIRMWARE_IMAGE_BYTES: usize = MAX_SDM_FIRMWARE_BYTES;

/// Error state recorded from the last cloud firmware check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckErrorKind {
    /// Local Panasonic SDM credentials or CA cert are absent.
    ConfigMissing,
    /// Localized i18n error key (`fw.error.*`) describing a network, TLS, or XML parse failure.
    Failed(&'static str),
}

/// Cached cloud firmware check payload stored in [`FirmwareCheckCache`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedCloudCheck {
    /// Parsed BT firmware release from Panasonic SDM (if check succeeded).
    pub release: Option<TechnicsSdmRelease>,
    /// Ordered voice-pack language packages from Panasonic SDM.
    pub vp_packages: Vec<TechnicsVpPackage>,
    /// Optional check failure (e.g. missing config).
    pub check_error: Option<CheckErrorKind>,
}

/// Per-device firmware state shared between the active session and any background FOTA task.
pub struct FirmwareController {
    device_id: String,
    address: String,
    fixture_dir: Option<PathBuf>,
    config_dir: PathBuf,
    cli_proxy: Option<String>,
    clock: Arc<dyn Clock>,
    rfcomm: Option<Arc<dyn RfcommConnector>>,
    cache: FirmwareCheckCache<CachedCloudCheck>,
    tracker: ActiveJobTracker,
    progress: ProgressSink,
    active_cancel: Mutex<Option<CancelFlag>>,
    last_check: Mutex<Option<CachedCloudCheck>>,
    last_update_available: Mutex<bool>,
}

impl FirmwareController {
    /// Construct a new [`FirmwareController`] for one bound Technics device.
    #[must_use]
    #[expect(
        clippy::too_many_arguments,
        reason = "wires per-device identity, runtime cache/tracker handles, and transport/clock dependencies"
    )]
    pub fn new(
        device_id: String,
        address: String,
        fixture_dir: Option<PathBuf>,
        config_dir: Option<PathBuf>,
        clock: Arc<dyn Clock>,
        rfcomm: Option<Arc<dyn RfcommConnector>>,
        cache: FirmwareCheckCache<CachedCloudCheck>,
        tracker: ActiveJobTracker,
        events: EventSink,
    ) -> Self {
        let progress =
            ProgressSink::with_clock(device_id.clone(), "firmware", events, Arc::clone(&clock));
        let initial_check = fixture_dir.as_deref().map(check::load_fixture_cloud_check);
        Self {
            device_id,
            address,
            fixture_dir,
            config_dir: config_dir.unwrap_or_else(default_config_dir),
            cli_proxy: None,
            clock,
            rfcomm,
            cache,
            tracker,
            progress,
            active_cancel: Mutex::new(None),
            last_check: Mutex::new(initial_check),
            last_update_available: Mutex::new(false),
        }
    }

    /// Override the proxy URL with an explicit CLI `--proxy` value (takes precedence over
    /// `technics-sdm.json` and environment variables).
    #[must_use]
    pub fn with_cli_proxy(mut self, proxy: Option<String>) -> Self {
        self.cli_proxy = proxy
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        self
    }

    /// Return `(update_available, latest_version)` from the most recent check or firmware section read.
    #[must_use]
    pub fn cached_update_summary(&self) -> (bool, Option<String>) {
        let avail = *self
            .last_update_available
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let ver = self
            .last_cloud_check()
            .and_then(|c| c.release)
            .map(|r| r.version);
        (avail, ver)
    }

    /// Snapshot the current background firmware job progress.
    #[must_use]
    pub fn progress_snapshot(&self) -> FirmwareProgressSnapshot {
        self.progress.snapshot()
    }

    /// Return the latest cached or fetched cloud check result.
    #[must_use]
    pub fn last_cloud_check(&self) -> Option<CachedCloudCheck> {
        self.last_check
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Build a [`TechnicsUpdateAssessment`] combining `identity` with the latest cached cloud check.
    #[must_use]
    pub fn assessment(&self, identity: TechnicsDeviceIdentity) -> TechnicsUpdateAssessment {
        let cached = self.last_cloud_check();
        let (release, vp_packages) = match cached {
            Some(c) => (c.release, c.vp_packages),
            None => (None, Vec::new()),
        };
        let res = assess_update(identity, release, None, vp_packages);
        *self
            .last_update_available
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = res.update_available;
        res
    }

    /// Validate preconditions for a Dual-TWS firmware installation BEFORE releasing RFCOMM.
    ///
    /// # Errors
    ///
    /// Returns [`ContractErrorCode::Busy`] if another job is active,
    /// [`ContractErrorCode::PreconditionFailed`] if battery/partner/SDM config preconditions fail,
    /// or [`ContractErrorCode::InvalidArgs`] if `local_file` is invalid or unreadable.
    pub async fn validate_firmware_install(
        &self,
        identity: &TechnicsDeviceIdentity,
        local_file: Option<&str>,
        view: &ResolvedCatalog<'_>,
    ) -> Result<Option<TechnicsSdmRelease>, ContractError> {
        if self.progress_snapshot().state.is_active() {
            return Err(ContractError::new(
                ContractErrorCode::Busy,
                tr(view, "fw.block.busy")?,
            ));
        }
        let assessment = self.assessment(identity.clone());
        if let Some(block) = assessment.flash_block_reason {
            return Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                format_block_reason(block, view)?,
            ));
        }

        if let Some(path) = local_file {
            let max_u64 = u64::try_from(MAX_FIRMWARE_IMAGE_BYTES).unwrap_or(u64::MAX);
            let valid = Path::new(path).is_absolute()
                && !path.trim().is_empty()
                && tokio::fs::metadata(path)
                    .await
                    .is_ok_and(|meta| meta.is_file() && meta.len() <= max_u64);
            if !valid {
                return Err(ContractError::invalid_args(tr(
                    view,
                    "error.local_file_missing",
                )?));
            }
        }

        if self.fixture_dir.is_none()
            && local_file.is_none()
            && load_sdm_config_from_dir(&self.config_dir).is_err()
        {
            return Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                tr(view, "fw.notice.config_missing")?,
            ));
        }

        Ok(assessment.release)
    }

    /// Spawn a validated Dual-TWS firmware installation job in the background.
    pub fn spawn_firmware_install(
        self: &Arc<Self>,
        identity: TechnicsDeviceIdentity,
        release: Option<TechnicsSdmRelease>,
        local_file: Option<String>,
    ) {
        let cancel = CancelFlag::new();
        *self
            .active_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(cancel.clone());
        let job_guard = self.tracker.begin_for_device(self.device_id.clone());
        let initial_state = if local_file.is_some() {
            FirmwareJobState::Verifying
        } else {
            FirmwareJobState::Downloading
        };
        self.progress
            .update(initial_state, 2, initial_state.as_str(), None);

        let controller = Arc::clone(self);
        tokio::spawn(async move {
            let _guard = job_guard;
            if controller.fixture_dir.is_some() {
                controller.run_fixture_job("firmware", &cancel).await;
            } else {
                controller
                    .run_live_firmware_job(identity, release, local_file, &cancel)
                    .await;
            }
            *controller
                .active_cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        });
    }

    /// Start a background Dual-TWS firmware installation job (`local_file` or Panasonic SDM download).
    ///
    /// # Errors
    ///
    /// Returns [`ContractError`] if another job is active, preconditions fail, or local/SDM
    /// source is unavailable.
    pub async fn start_firmware_install(
        self: &Arc<Self>,
        identity: TechnicsDeviceIdentity,
        local_file: Option<String>,
        view: &ResolvedCatalog<'_>,
    ) -> Result<(), ContractError> {
        let release = self
            .validate_firmware_install(&identity, local_file.as_deref(), view)
            .await?;
        self.spawn_firmware_install(identity, release, local_file);
        Ok(())
    }

    /// Validate preconditions for a Dual-TWS voice-pack installation BEFORE releasing RFCOMM.
    ///
    /// # Errors
    ///
    /// Returns [`ContractErrorCode::Busy`] if another job is active,
    /// [`ContractErrorCode::PreconditionFailed`] if battery/partner preconditions fail, or
    /// [`ContractErrorCode::InvalidArgs`] if `lang_code` is unknown.
    pub fn validate_voice_pack_install(
        &self,
        identity: &TechnicsDeviceIdentity,
        lang_code: &str,
        view: &ResolvedCatalog<'_>,
    ) -> Result<TechnicsVpPackage, ContractError> {
        if self.progress_snapshot().state.is_active() {
            return Err(ContractError::new(
                ContractErrorCode::Busy,
                tr(view, "fw.block.busy")?,
            ));
        }
        let assessment = self.assessment(identity.clone());
        if let Some(block) = assessment.flash_block_reason {
            return Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                format_block_reason(block, view)?,
            ));
        }

        assessment
            .vp_packages
            .iter()
            .find(|p| p.code.eq_ignore_ascii_case(lang_code))
            .cloned()
            .ok_or_else(|| {
                ContractError::invalid_args(format!("unknown voice pack language: {lang_code}"))
            })
    }

    /// Spawn a validated Dual-TWS voice-pack installation job in the background.
    pub fn spawn_voice_pack_install(
        self: &Arc<Self>,
        identity: TechnicsDeviceIdentity,
        pkg: TechnicsVpPackage,
    ) {
        let cancel = CancelFlag::new();
        *self
            .active_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(cancel.clone());
        let job_guard = self.tracker.begin_for_device(self.device_id.clone());
        self.progress.update(
            FirmwareJobState::Downloading,
            2,
            FirmwareJobState::Downloading.as_str(),
            Some(pkg.label.clone()),
        );

        let controller = Arc::clone(self);
        tokio::spawn(async move {
            let _guard = job_guard;
            if controller.fixture_dir.is_some() {
                controller.run_fixture_job(&pkg.code, &cancel).await;
            } else {
                controller.run_live_vp_job(identity, pkg, &cancel).await;
            }
            *controller
                .active_cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        });
    }

    /// Start a background Dual-TWS voice-pack language installation job (`VG-AZ100`).
    ///
    /// # Errors
    ///
    /// Returns [`ContractError`] if another job is active, preconditions fail, or the language
    /// code is unavailable.
    pub fn start_voice_pack_install(
        self: &Arc<Self>,
        identity: TechnicsDeviceIdentity,
        lang_code: &str,
        view: &ResolvedCatalog<'_>,
    ) -> Result<(), ContractError> {
        let pkg = self.validate_voice_pack_install(&identity, lang_code, view)?;
        self.spawn_voice_pack_install(identity, pkg);
        Ok(())
    }

    /// Signal cancellation for an active cancellable firmware/voice-pack job.
    ///
    /// Progress remains active until the background FOTA task observes the cancellation flag and
    /// releases RFCOMM cleanly, preventing concurrent flashes or premature transport reopens.
    ///
    /// # Errors
    ///
    /// Returns [`ContractErrorCode::PreconditionFailed`] when no cancellable job phase is active.
    pub fn cancel_active(&self) -> Result<(), ContractError> {
        let snap = self.progress_snapshot();
        if !snap.state.is_active() || !snap.state.is_cancellable() {
            return Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                "firmware update cannot be cancelled at this stage",
            ));
        }
        let flag = self
            .active_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(flag) = flag {
            flag.cancel();
            Ok(())
        } else {
            Err(ContractError::new(
                ContractErrorCode::PreconditionFailed,
                "no active firmware update to cancel",
            ))
        }
    }
}

/// Map a [`FirmwareError`] variant to its stable localized `fw.error.*` catalog key.
#[must_use]
pub const fn firmware_error_i18n_key(err: &FirmwareError) -> &'static str {
    match err {
        FirmwareError::InvalidArgs(_) => "fw.error.local_file",
        FirmwareError::ConfigMissing(_) => "fw.error.config_missing",
        FirmwareError::Precondition(_) => "fw.error.precondition",
        FirmwareError::Network(_) => "fw.error.network",
        FirmwareError::Transport(_) => "fw.error.transport",
        FirmwareError::Protocol(_) => "fw.error.protocol",
        FirmwareError::Verification(_) => "fw.error.verification",
        FirmwareError::Timeout(_) => "fw.error.timeout",
        _ => "fw.error.failed",
    }
}

/// Format a [`open_audioctl_technics::FlashBlockReason`] using the resolved locale catalog.
///
/// # Errors
///
/// Returns [`ContractError`] if a translation key is missing.
pub fn format_block_reason(
    block: open_audioctl_technics::FlashBlockReason,
    view: &ResolvedCatalog<'_>,
) -> Result<String, ContractError> {
    match block {
        open_audioctl_technics::FlashBlockReason::PartnerDisconnected => {
            Ok(tr(view, "fw.block.partner_missing")?.to_owned())
        }
        open_audioctl_technics::FlashBlockReason::BatteryTooLow {
            side,
            percent,
            min_percent,
        } => {
            let key = match side {
                open_audioctl_technics::EarbudSide::Left => "fw.block.battery_low_left",
                open_audioctl_technics::EarbudSide::Right => "fw.block.battery_low_right",
            };
            Ok(tr(view, key)?
                .replace("{percent}", &percent.to_string())
                .replace("{min}", &min_percent.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use open_audioctl_contract::{BoxFuture, Locale};
    use tokio::sync::Notify;

    use super::*;
    use crate::i18n::load_catalog;

    struct GatedClock {
        entered: Arc<Notify>,
        release: Arc<Notify>,
    }

    impl Clock for GatedClock {
        fn now(&self) -> Instant {
            Instant::now()
        }

        fn sleep(&self, _duration: Duration) -> BoxFuture<'_, ()> {
            let entered = Arc::clone(&self.entered);
            let release = Arc::clone(&self.release);
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
            })
        }
    }

    fn ready_identity() -> TechnicsDeviceIdentity {
        TechnicsDeviceIdentity {
            partner_exists: true,
            battery_left: Some(85),
            battery_right: Some(85),
            ..TechnicsDeviceIdentity::default()
        }
    }

    #[tokio::test]
    async fn cancel_keeps_job_active_until_background_task_exits_and_rejects_concurrent_install() {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let clock: Arc<dyn Clock> = Arc::new(GatedClock {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        });
        let controller = Arc::new(FirmwareController::new(
            "technics-eah-az100-test".to_owned(),
            "00:11:22:33:44:55".to_owned(),
            Some(PathBuf::from("/nonexistent-fixture-fallback")),
            None,
            clock,
            None,
            FirmwareCheckCache::default(),
            ActiveJobTracker::new(),
            EventSink::noop(),
        ));
        let catalog = load_catalog().expect("catalog");
        let en = Locale::english();
        let view = catalog.for_locale(&en);

        // Idle cancel must fail with PreconditionFailed.
        let idle_err = controller
            .cancel_active()
            .expect_err("idle cancel must fail");
        assert_eq!(idle_err.code, ContractErrorCode::PreconditionFailed);

        // Start a fixture FOTA job and wait until the background task is actively blocked in stage 1.
        controller
            .start_firmware_install(ready_identity(), None, &view)
            .await
            .expect("start fixture install");
        entered.notified().await;

        // Request cancellation while the background task is still running/blocked.
        controller.cancel_active().expect("cancel active job");

        // Progress MUST remain active until the background task actually observes cancel and exits.
        let mid_snap = controller.progress_snapshot();
        assert!(
            mid_snap.state.is_active(),
            "job must stay active until background FOTA task exits cleanly"
        );
        assert_ne!(mid_snap.state, FirmwareJobState::Cancelled);

        // A second concurrent start_firmware_install MUST still be rejected with Busy.
        let concurrent_err = controller
            .start_firmware_install(ready_identity(), None, &view)
            .await
            .expect_err("second concurrent install must fail with Busy");
        assert_eq!(concurrent_err.code, ContractErrorCode::Busy);

        // Unblock the background task so it observes the cancel flag and transitions to Cancelled.
        release.notify_waiters();
        tokio::time::timeout(Duration::from_secs(2), async {
            while controller.progress_snapshot().state != FirmwareJobState::Cancelled {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("background FOTA task reached Cancelled");

        assert!(!controller.progress_snapshot().state.is_active());

        // Subsequent cancel now fails with PreconditionFailed.
        let post_err = controller
            .cancel_active()
            .expect_err("post-cancel must fail");
        assert_eq!(post_err.code, ContractErrorCode::PreconditionFailed);
    }
}
