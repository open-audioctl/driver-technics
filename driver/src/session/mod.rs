//! Active Technics device session, transport management, and `AudioDeviceSession` implementation.

mod writes;

use std::sync::Arc;

use open_audioctl_contract::{
    ActionInput, AudioDeviceSession, BoxFuture, Confirmation, ContractError, ContractErrorCode,
    ControlValue, DeviceDescriptor, DeviceSnapshot, DiscoveredTransport, EventSink, Locale,
    LocaleCatalog, MatchedDevice, Metric, ResolvedCatalog, RpcEvent, SectionSnapshot, Snapshot,
    validate,
};
use open_audioctl_technics::{
    AIROHA_BLE_NOTIFY_UUID, AIROHA_BLE_WRITE_UUID, AIROHA_SPP_UUID, AmbientMode,
    FixtureDeviceState, FixtureRaceStream, ModelSpec, NoiseDetail, NoiseSectionState, OutsideMode,
    RaceSession, TechnicsDeviceIdentity, TechnicsError, TwsBatteryReading, connect_technics_stream,
    match_model, read_battery_live, read_controls_state, read_device_identity, read_device_state,
    read_eq_state, read_noise_state, read_voice_state,
};
use open_audioctl_transport::{BleGattTransport, ByteStream, Clock, RfcommConnector};
use open_audioctl_transport_linux::{LinuxBleGattTransport, LinuxRfcommConnector};

use crate::firmware_job::FirmwareController;
use crate::{StreamFactory, TechnicsDriver, TechnicsDriverMode, i18n, snapshots};

struct SessionConnector {
    matched: MatchedDevice,
    spec: &'static ModelSpec,
    address: String,
    uuids: Vec<String>,
    mode: TechnicsDriverMode,
    clock: Arc<dyn Clock>,
    rfcomm: Option<Arc<dyn RfcommConnector>>,
    stream_factory: Option<StreamFactory>,
}

impl SessionConnector {
    async fn open(
        &self,
        view: &ResolvedCatalog<'_>,
    ) -> Result<RaceSession<Box<dyn ByteStream>>, ContractError> {
        let stream: Box<dyn ByteStream> = if let Some(factory) = &self.stream_factory {
            factory(&self.matched, self.spec)?
        } else {
            match &self.mode {
                TechnicsDriverMode::Fixture { .. } => {
                    Box::new(FixtureRaceStream::new(FixtureDeviceState::default()))
                }
                TechnicsDriverMode::Live => {
                    let rfcomm_conn = self
                        .rfcomm
                        .clone()
                        .unwrap_or_else(|| Arc::new(LinuxRfcommConnector::new()));
                    let has_spp = self
                        .uuids
                        .iter()
                        .any(|u| u.eq_ignore_ascii_case(AIROHA_SPP_UUID));
                    let addr_owned = self.address.clone();
                    let mut open_ble = || -> open_audioctl_transport::BoxFuture<
                        '_,
                        Result<Box<dyn BleGattTransport>, open_audioctl_transport::TransportError>,
                    > {
                        let addr = addr_owned.clone();
                        Box::pin(async move {
                            let gatt = LinuxBleGattTransport::connect(
                                &addr,
                                &[AIROHA_BLE_WRITE_UUID, AIROHA_BLE_NOTIFY_UUID],
                            )
                            .await?;
                            Ok(Box::new(gatt) as Box<dyn BleGattTransport>)
                        })
                    };
                    connect_technics_stream(
                        &self.address,
                        rfcomm_conn.as_ref(),
                        self.clock.as_ref(),
                        has_spp || self.uuids.is_empty(),
                        true,
                        &mut open_ble,
                    )
                    .await
                    .map_err(|err| map_technics_error(&err, view))?
                }
            }
        };
        Ok(RaceSession::new(stream, Arc::clone(&self.clock)))
    }
}

pub(super) struct TechnicsSession {
    descriptor: DeviceDescriptor,
    catalog: Arc<LocaleCatalog>,
    connector: SessionConnector,
    race: Option<RaceSession<Box<dyn ByteStream>>>,
    last_noise: Option<NoiseSectionState>,
    last_battery: Option<TwsBatteryReading>,
    last_identity: Option<TechnicsDeviceIdentity>,
    fw: Arc<FirmwareController>,
    events: EventSink,
}

impl TechnicsSession {
    pub(super) async fn open(
        driver: &TechnicsDriver,
        device: &MatchedDevice,
        events: EventSink,
    ) -> Result<Self, ContractError> {
        let en = Locale::english();
        let view = driver.catalog.for_locale(&en);

        let Some((spec, candidate)) = device
            .candidates
            .iter()
            .find_map(|c| match_model(c).map(|s| (s, c)))
        else {
            return Err(ContractError::new(
                ContractErrorCode::UnknownDevice,
                i18n::tr(&view, "error.unknown_device")?,
            ));
        };

        let DiscoveredTransport::Bluetooth { address, uuids, .. } = &candidate.transport else {
            return Err(ContractError::new(
                ContractErrorCode::UnknownDevice,
                i18n::tr(&view, "error.unknown_device")?,
            ));
        };

        let fixture_dir = match &driver.mode {
            TechnicsDriverMode::Fixture { dir } => Some(dir.clone()),
            TechnicsDriverMode::Live => None,
        };
        let rfcomm: Option<Arc<dyn RfcommConnector>> =
            if driver.stream_factory.is_none() && matches!(driver.mode, TechnicsDriverMode::Live) {
                Some(Arc::new(LinuxRfcommConnector::new()))
            } else {
                None
            };

        let connector = SessionConnector {
            matched: device.clone(),
            spec,
            address: address.clone(),
            uuids: uuids.clone(),
            mode: driver.mode.clone(),
            clock: Arc::clone(&driver.clock),
            rfcomm: rfcomm.clone(),
            stream_factory: driver.stream_factory.clone(),
        };
        let race = connector.open(&view).await?;

        let fw_ctrl = Arc::new(
            FirmwareController::new(
                device.binding.descriptor.id.clone(),
                address.clone(),
                fixture_dir,
                driver.config_dir.clone(),
                Arc::clone(&driver.clock),
                rfcomm,
                driver.fw_cache.clone(),
                driver.job_tracker.clone(),
                events.clone(),
            )
            .with_cli_proxy(driver.cli_proxy.clone()),
        );

        Ok(Self {
            descriptor: device.binding.descriptor.clone(),
            catalog: Arc::clone(&driver.catalog),
            connector,
            race: Some(race),
            last_noise: None,
            last_battery: None,
            last_identity: None,
            fw: fw_ctrl,
            events,
        })
    }

    fn is_fota_active(&self) -> bool {
        self.fw.progress_snapshot().state.is_active()
    }

    async fn ensure_race(
        &mut self,
        view: &ResolvedCatalog<'_>,
    ) -> Result<&mut RaceSession<Box<dyn ByteStream>>, ContractError> {
        if self.is_fota_active() {
            return Err(ContractError::new(
                ContractErrorCode::Busy,
                i18n::tr(view, "fw.block.busy")?,
            ));
        }
        if self.race.is_none() {
            let opened = self.connector.open(view).await?;
            self.race = Some(opened);
        }
        self.race.as_mut().ok_or_else(|| {
            ContractError::new(
                ContractErrorCode::TransportError,
                i18n::tr(view, "error.transport").unwrap_or("technics bluetooth transport error"),
            )
        })
    }

    fn cached_noise_for_overview(&self) -> NoiseSectionState {
        if let Some(noise) = &self.last_noise {
            return noise.clone();
        }
        NoiseSectionState {
            mode: OutsideMode::Off,
            anc_level: 100,
            ambient_level: 100,
            adaptive_anc: false,
            ambient_mode: AmbientMode::Transparent,
            ambient_pause_music: false,
            anc_adjust: None,
            outside_toggle: None,
            battery: self.cached_battery(),
        }
    }

    fn cached_battery(&self) -> TwsBatteryReading {
        if let Some(bat) = &self.last_battery {
            return bat.clone();
        }
        if let Some(id) = &self.last_identity {
            return TwsBatteryReading {
                left: id.battery_left,
                right: id.battery_right,
                case: None,
                agent_is_right: id.agent_is_right,
                partner_exists: id.partner_exists,
            };
        }
        TwsBatteryReading::default()
    }

    fn build_firmware_section_with_identity(
        &self,
        id: TechnicsDeviceIdentity,
        view: &ResolvedCatalog<'_>,
    ) -> Result<SectionSnapshot, ContractError> {
        let assessment = self.fw.assessment(id);
        let check_err = self.fw.last_cloud_check().and_then(|c| c.check_error);
        let progress = self.fw.progress_snapshot();
        snapshots::firmware::build_firmware_section(
            &self.descriptor.id,
            &assessment,
            check_err.as_ref(),
            &progress,
            view,
        )
    }

    async fn build_overview_snapshot(
        &mut self,
        view: &ResolvedCatalog<'_>,
    ) -> Result<DeviceSnapshot, ContractError> {
        let noise = if self.is_fota_active() {
            self.cached_noise_for_overview()
        } else {
            let race = self.ensure_race(view).await?;
            let state = read_noise_state(race, NoiseDetail::Overview)
                .await
                .map_err(|e| map_technics_error(&e, view))?;
            self.last_battery = Some(state.battery.clone());
            self.last_noise = Some(state.clone());
            state
        };
        let (update_avail, latest) = self.fw.cached_update_summary();
        let progress = self.fw.progress_snapshot();
        snapshots::build_overview(
            &self.descriptor,
            &noise,
            update_avail,
            latest.as_deref(),
            &progress,
            view,
        )
    }

    async fn build_section(
        &mut self,
        section_id: &str,
        view: &ResolvedCatalog<'_>,
    ) -> Result<SectionSnapshot, ContractError> {
        let dev_id = self.descriptor.id.clone();
        match section_id {
            "noise" => {
                let race = self.ensure_race(view).await?;
                let state = read_noise_state(race, NoiseDetail::Full)
                    .await
                    .map_err(|e| map_technics_error(&e, view))?;
                self.last_battery = Some(state.battery.clone());
                self.last_noise = Some(state.clone());
                snapshots::build_noise_section(&dev_id, &state, view)
            }
            "eq" => {
                let race = self.ensure_race(view).await?;
                let state = read_eq_state(race)
                    .await
                    .map_err(|e| map_technics_error(&e, view))?;
                snapshots::build_eq_section(&dev_id, &state, view)
            }
            "controls" => {
                let race = self.ensure_race(view).await?;
                let state = read_controls_state(race)
                    .await
                    .map_err(|e| map_technics_error(&e, view))?;
                snapshots::build_controls_section(&dev_id, &state, view)
            }
            "voice" => {
                let race = self.ensure_race(view).await?;
                let state = read_voice_state(race)
                    .await
                    .map_err(|e| map_technics_error(&e, view))?;
                snapshots::build_voice_section(&dev_id, &state, view)
            }
            "device" => {
                let race = self.ensure_race(view).await?;
                let state = read_device_state(race)
                    .await
                    .map_err(|e| map_technics_error(&e, view))?;
                snapshots::build_device_section(&dev_id, &state, view)
            }
            "firmware" => {
                let id = if self.is_fota_active() {
                    self.last_identity.clone().unwrap_or_default()
                } else {
                    let race = self.ensure_race(view).await?;
                    let fresh = read_device_identity(race).await;
                    self.last_identity = Some(fresh.clone());
                    fresh
                };
                self.build_firmware_section_with_identity(id, view)
            }
            _ => Err(ContractError::new(
                ContractErrorCode::UnknownSection,
                i18n::tr(view, "error.unknown_section")?,
            )),
        }
    }
}

impl AudioDeviceSession for TechnicsSession {
    fn descriptor(&self) -> &DeviceDescriptor {
        &self.descriptor
    }

    fn read_overview<'a>(
        &'a mut self,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<DeviceSnapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            self.build_overview_snapshot(&view).await
        })
    }

    fn read_metrics<'a>(
        &'a mut self,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<Vec<Metric>, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            let reading = if self.is_fota_active() {
                self.cached_battery()
            } else {
                let race = self.ensure_race(&view).await?;
                let live = read_battery_live(race, None).await;
                self.last_battery = Some(live.clone());
                live
            };
            snapshots::build_battery_metrics(&reading, &view)
        })
    }

    fn read_section<'a>(
        &'a mut self,
        section_id: &'a str,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<SectionSnapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            self.build_section(section_id, &view).await
        })
    }

    fn set_control<'a>(
        &'a mut self,
        control_id: &'a str,
        value: ControlValue,
        confirmation: Confirmation,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<Snapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            let Some(section_id) = Self::section_for_control(control_id) else {
                return Err(ContractError::new(
                    ContractErrorCode::UnknownControl,
                    i18n::tr(&view, "error.unknown_control")?,
                ));
            };

            // Enforce confirmation BEFORE any RFCOMM/BLE device I/O.
            if Self::requires_confirmation(control_id) && !confirmation.is_confirmed() {
                return Err(ContractError::confirmation_required(control_id));
            }

            let current_sec = self.build_section(section_id, &view).await?;
            let Some(ctrl) = Self::find_control(&current_sec, control_id) else {
                return Err(ContractError::new(
                    ContractErrorCode::UnknownControl,
                    i18n::tr(&view, "error.unknown_control")?,
                ));
            };

            // Pre-I/O validation: read-only, bounds/options/curve-revision, then confirmation.
            validate::validate_control_write(ctrl, &value)?;
            if ctrl.confirm.is_some() && !confirmation.is_confirmed() {
                return Err(ContractError::confirmation_required(control_id));
            }

            self.apply_control_write(control_id, value, &view).await?;

            self.events.emit(RpcEvent::section_changed(
                self.descriptor.id.clone(),
                section_id.to_owned(),
            ));
            if section_id == "noise" {
                self.events
                    .emit(RpcEvent::overview_changed(self.descriptor.id.clone()));
            }
            if control_id == "mode" {
                let overview = self.build_overview_snapshot(&view).await?;
                return Ok(Snapshot::overview(overview));
            }
            let updated = self.build_section(section_id, &view).await?;
            Ok(Snapshot::Section(updated))
        })
    }

    fn invoke_action<'a>(
        &'a mut self,
        action_id: &'a str,
        args: ActionInput,
        confirmation: Confirmation,
        locale: &'a Locale,
    ) -> BoxFuture<'a, Result<Snapshot, ContractError>> {
        Box::pin(async move {
            let catalog = Arc::clone(&self.catalog);
            let view = catalog.for_locale(locale);
            let Some(section_id) = Self::section_for_control(action_id) else {
                return Err(ContractError::new(
                    ContractErrorCode::UnknownControl,
                    i18n::tr(&view, "error.unknown_control")?,
                ));
            };

            // Cancel is invoked via Progress.cancel_action_id (no separate Action control)
            // and must never re-open or touch self.race.
            if action_id == "cancel_firmware" {
                if args.option.is_some() || args.local_file.is_some() {
                    return Err(ContractError::invalid_args(
                        "cancel_firmware does not accept arguments",
                    ));
                }
                self.fw.cancel_active()?;
                let id = self.last_identity.clone().unwrap_or_default();
                let updated = self.build_firmware_section_with_identity(id, &view)?;
                self.events.emit(RpcEvent::section_changed(
                    self.descriptor.id.clone(),
                    "firmware".to_owned(),
                ));
                return Ok(Snapshot::Section(updated));
            }

            if self.is_fota_active() {
                return Err(ContractError::new(
                    ContractErrorCode::Busy,
                    i18n::tr(&view, "fw.block.busy")?,
                ));
            }

            // Enforce confirmation BEFORE any RFCOMM/BLE device I/O.
            if Self::requires_confirmation(action_id) && !confirmation.is_confirmed() {
                return Err(ContractError::confirmation_required(action_id));
            }

            let current_sec = self.build_section(section_id, &view).await?;
            let Some(ctrl) = Self::find_control(&current_sec, action_id) else {
                return Err(ContractError::new(
                    ContractErrorCode::UnknownControl,
                    i18n::tr(&view, "error.unknown_control")?,
                ));
            };

            // Pre-I/O validation: read-only, options/local_file, then confirmation.
            validate::validate_action_input(ctrl, &args)?;
            if ctrl.confirm.is_some() && !confirmation.is_confirmed() {
                return Err(ContractError::confirmation_required(action_id));
            }

            self.dispatch_action(action_id, args, &view).await?;

            let updated = self.build_section(section_id, &view).await?;
            self.events.emit(RpcEvent::section_changed(
                self.descriptor.id.clone(),
                section_id.to_owned(),
            ));
            Ok(Snapshot::Section(updated))
        })
    }

    fn close(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.race = None;
        })
    }
}

fn map_technics_error(err: &TechnicsError, view: &ResolvedCatalog<'_>) -> ContractError {
    match err {
        TechnicsError::InvalidArgs(msg) => ContractError::invalid_args(msg.clone()),
        TechnicsError::Timeout(_) => ContractError::new(
            ContractErrorCode::Timeout,
            i18n::tr(view, "error.timeout").unwrap_or("technics device timed out"),
        ),
        TechnicsError::Protocol(_) => ContractError::new(
            ContractErrorCode::ProtocolError,
            i18n::tr(view, "error.protocol").unwrap_or("unexpected technics protocol response"),
        ),
        TechnicsError::Disconnected => ContractError::new(
            ContractErrorCode::UnknownDevice,
            i18n::tr(view, "error.unknown_device").unwrap_or("technics device disconnected"),
        ),
        TechnicsError::Transport(_) => ContractError::new(
            ContractErrorCode::TransportError,
            i18n::tr(view, "error.transport").unwrap_or("technics bluetooth transport error"),
        ),
        _ => ContractError::new(ContractErrorCode::InternalError, err.to_string()),
    }
}
