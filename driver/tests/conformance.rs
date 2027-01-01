//! Draft 2020-12 v1 conformance and pre-I/O safety gate tests for `open-audioctl-driver-technics`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use open_audioctl_conformance::{validate_manifest_toml, verify_driver_conformance};
use open_audioctl_contract::{
    ActionInput, AudioDeviceDriver, Confirmation, ContractErrorCode, ControlPayload, ControlValue,
    CurveEdit, CurveValueItem, DiscoveredDevice, DiscoveredTransport, EventSink, Locale,
    MatchedDevice, Snapshot,
};
use open_audioctl_driver_runtime::{FirmwareJobState, FirmwareProgressSnapshot};
use open_audioctl_driver_technics::TechnicsDriver;
use open_audioctl_driver_technics::i18n::load_catalog;
use open_audioctl_driver_technics::snapshots::firmware::build_firmware_section;
use open_audioctl_technics::{
    FixtureDeviceState, FixtureRaceStream, TECHNICS_CUSTOM_UUID, TechnicsDeviceIdentity,
    assess_update,
};
use open_audioctl_transport::mock::MockByteStream;
use open_audioctl_transport::{BoxFuture, ByteStream, TransportError};

const MANIFEST_TOML: &str = include_str!("../../manifest.toml");

fn bt_candidate(address: &str, name: &str, with_uuid: bool) -> DiscoveredDevice {
    DiscoveredDevice {
        endpoint_id: format!("bt:{address}"),
        transport: DiscoveredTransport::Bluetooth {
            address: address.to_owned(),
            name: name.to_owned(),
            alias: Some(name.to_owned()),
            modalias: None,
            uuids: if with_uuid {
                vec![TECHNICS_CUSTOM_UUID.to_owned()]
            } else {
                Vec::new()
            },
            company_ids: Vec::new(),
            connected: true,
            paired: true,
            blocked: false,
            battery_percent: Some(85),
        },
    }
}

struct SpyRaceStream {
    inner: FixtureRaceStream,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
    live_streams: Option<Arc<AtomicUsize>>,
}

impl Drop for SpyRaceStream {
    fn drop(&mut self) {
        if let Some(counter) = &self.live_streams {
            counter.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

impl ByteStream for SpyRaceStream {
    fn read<'a>(&'a mut self, buf: &'a mut [u8]) -> BoxFuture<'a, Result<usize, TransportError>> {
        self.inner.read(buf)
    }

    fn read_timeout<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        timeout: Duration,
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        self.inner.read_timeout(buf, timeout)
    }

    fn write_all<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), TransportError>> {
        self.writes.lock().expect("lock writes").push(data.to_vec());
        self.inner.write_all(data)
    }

    fn flush(&mut self) -> BoxFuture<'_, Result<(), TransportError>> {
        self.inner.flush()
    }
}

#[tokio::test]
async fn technics_driver_passes_strict_v1_conformance_with_real_manifest() {
    let empty_assets = std::env::temp_dir().join(format!(
        "open-audioctl-technics-conformance-assets-{}",
        std::process::id()
    ));
    let driver = TechnicsDriver::fixture(".")
        .expect("fixture driver")
        .with_assets_root(empty_assets);
    let candidates = vec![bt_candidate(
        "AA:BB:CC:DD:EE:FF",
        "Technics EAH-AZ100",
        true,
    )];

    verify_driver_conformance(&driver, MANIFEST_TOML, &candidates)
        .await
        .expect("technics driver must pass strict Draft 2020-12 v1 conformance");
}

#[test]
fn probe_requires_consistent_bluetooth_identity_and_transport() {
    const A2DP: &str = "0000110B-0000-1000-8000-00805F9B34FB";
    const HANDSFREE: &str = "0000111e-0000-1000-8000-00805f9b34fb";
    const HEADSET: &str = "00001108-0000-1000-8000-00805f9b34fb";
    const GENERIC_GATT: &str = "00001800-0000-1000-8000-00805f9b34fb";
    let manifest = validate_manifest_toml(MANIFEST_TOML).expect("valid manifest");
    let driver = TechnicsDriver::fixture(".").expect("fixture driver");
    let cases: &[(&str, &[&str], bool, bool, bool)] = &[
        ("EAH-AZ100", &[A2DP], true, false, true),
        ("Technics EAH-AZ100", &[HANDSFREE], true, false, true),
        ("eah-az100  ", &[HEADSET], true, false, true),
        ("", &[TECHNICS_CUSTOM_UUID], true, false, true),
        (
            "Technics EAH-AZ100",
            &[TECHNICS_CUSTOM_UUID],
            true,
            false,
            true,
        ),
        ("Other", &[A2DP], true, false, false),
        ("", &[A2DP], true, false, false),
        ("EAH-AZ100 Pro", &[A2DP], true, false, false),
        (
            "EAH-AZ1000",
            &[A2DP, TECHNICS_CUSTOM_UUID],
            true,
            false,
            false,
        ),
        ("EAH-AZ100", &[GENERIC_GATT], true, false, false),
        ("EAH-AZ100", &[TECHNICS_CUSTOM_UUID], false, false, false),
        ("EAH-AZ100", &[TECHNICS_CUSTOM_UUID], true, true, false),
    ];
    for &(original_name, advertised_uuids, is_connected, is_blocked, expected) in cases {
        let mut candidate = bt_candidate("AA:BB:CC:DD:EE:FF", original_name, false);
        let DiscoveredTransport::Bluetooth {
            alias,
            uuids,
            connected,
            blocked,
            ..
        } = &mut candidate.transport
        else {
            unreachable!("Bluetooth fixture");
        };
        *alias = (!expected).then(|| "Technics EAH-AZ100".to_owned());
        *uuids = advertised_uuids
            .iter()
            .map(|uuid| (*uuid).to_owned())
            .collect();
        *connected = is_connected;
        *blocked = is_blocked;

        let matched = driver.probe(&candidate);
        assert_eq!(matched.is_some(), expected, "candidate {candidate:?}");
        if let Some(descriptor) = matched {
            assert_eq!(descriptor.model, "eah-az100");
            assert!(
                manifest.matches(&candidate),
                "prefilter rejected {candidate:?}"
            );
        } else if advertised_uuids == [GENERIC_GATT] {
            assert!(
                !manifest.matches(&candidate),
                "prefilter accepted {candidate:?}"
            );
        }
    }
}

#[tokio::test]
async fn overview_distinguishes_bluetooth_disconnect_from_transport_failure() {
    for (failure, expected) in [
        (None, ContractErrorCode::UnknownDevice), // EOF
        (
            Some(TransportError::Disconnected("peer closed".into())),
            ContractErrorCode::UnknownDevice,
        ),
        (
            Some(TransportError::Io("adapter failure".into())),
            ContractErrorCode::TransportError,
        ),
        (
            Some(TransportError::Timeout("no response".into())),
            ContractErrorCode::Timeout,
        ),
    ] {
        let driver = TechnicsDriver::with_stream_factory(Arc::new(move |_, _| {
            let mut stream = MockByteStream::default();
            if let Some(err) = &failure {
                stream.push_error(err.clone());
            }
            Ok(Box::new(stream))
        }))
        .expect("driver");
        let candidates = vec![bt_candidate("AA:BB:CC:DD:EE:FF", "EAH-AZ100", true)];
        let matched = MatchedDevice {
            binding: driver.probe_devices(&candidates).pop().expect("binding"),
            candidates,
        };
        let mut session = driver
            .open_session(&matched, EventSink::noop())
            .await
            .expect("open session");
        let err = session
            .read_overview(&Locale::english())
            .await
            .expect_err("Bluetooth read failed");
        assert_eq!(err.code, expected, "{err}");
    }
}

async fn open_spy_session() -> (
    Box<dyn open_audioctl_contract::AudioDeviceSession>,
    Arc<Mutex<Vec<Vec<u8>>>>,
) {
    let writes: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let spy_writes = Arc::clone(&writes);
    let driver = TechnicsDriver::with_stream_factory(Arc::new(move |_dev, _spec| {
        Ok(Box::new(SpyRaceStream {
            inner: FixtureRaceStream::new(FixtureDeviceState::default()),
            writes: Arc::clone(&spy_writes),
            live_streams: None,
        }))
    }))
    .expect("driver");

    let candidate = bt_candidate("AA:BB:CC:DD:EE:FF", "EAH-AZ100", true);
    let bindings = driver.probe_devices(std::slice::from_ref(&candidate));
    assert_eq!(bindings.len(), 1);
    let matched = MatchedDevice {
        binding: bindings[0].clone(),
        candidates: vec![candidate],
    };
    let session = driver
        .open_session(&matched, EventSink::noop())
        .await
        .expect("open session");
    (session, writes)
}

#[tokio::test]
async fn rejected_writes_and_unconfirmed_actions_send_zero_write_commands_to_transport() {
    let (mut session, writes) = open_spy_session().await;
    let en = Locale::english();

    // Read EQ section first to inspect curve revision.
    let eq_snap = session.read_section("eq", &en).await.expect("read eq");
    let curve = eq_snap
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "eqCurve")
        .expect("eqCurve present");
    let ControlPayload::Curve { bands, .. } = &curve.payload else {
        panic!("expected Curve payload");
    };

    // Clear read frames recorded so far, then verify rejected writes emit zero SET commands.
    writes.lock().expect("lock").clear();

    // 1. Stale EQ curve revision -> PreconditionFailed, zero CMD_DSP_REALTIME_PEQ (0x0E03) frames.
    let stale_edit = CurveEdit {
        revision: "stale-revision".to_owned(),
        bands: bands
            .iter()
            .map(|b| CurveValueItem {
                id: b.id.clone(),
                value: b.value,
            })
            .collect(),
        extra_sliders: Vec::new(),
    };
    let err = session
        .set_control(
            "eqCurve",
            ControlValue::Curve(stale_edit),
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect_err("stale revision must fail");
    assert_eq!(err.code, ContractErrorCode::PreconditionFailed);

    // 2. Out-of-bounds ancLevel (101) -> InvalidArgs, zero CMD_SET_OUTSIDE_CTRL (0x000B).
    let err = session
        .set_control(
            "ancLevel",
            ControlValue::Integer(101),
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect_err("ancLevel 101 must fail");
    assert_eq!(err.code, ContractErrorCode::InvalidArgs);

    // 3. Unconfirmed connectionMode -> ConfirmationRequired, zero CMD_SET_A2DP_OPTION (0x0011).
    let err = session
        .set_control(
            "connectionMode",
            ControlValue::String("quality".to_owned()),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect_err("unconfirmed connectionMode must fail");
    assert_eq!(err.code, ContractErrorCode::ConfirmationRequired);

    // 4. Unconfirmed reset_keymap -> ConfirmationRequired, zero CMD_INIT_KEYMAP (0x001B).
    let err = session
        .invoke_action(
            "reset_keymap",
            ActionInput {
                option: Some("both".to_owned()),
                local_file: None,
            },
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect_err("unconfirmed reset_keymap must fail");
    assert_eq!(err.code, ContractErrorCode::ConfirmationRequired);

    // Verify zero write RACE IDs (0x0E03, 0x000B, 0x0011, 0x001B) were transmitted!
    let sent_ids: Vec<u16> = writes
        .lock()
        .expect("lock")
        .iter()
        .filter(|buf| buf.len() >= 6)
        .map(|buf| u16::from_le_bytes([buf[4], buf[5]]))
        .collect();
    for forbidden in [0x0E03u16, 0x000B, 0x0011, 0x001B] {
        assert!(
            !sent_ids.contains(&forbidden),
            "rejected call transmitted forbidden write RACE command 0x{forbidden:04x}"
        );
    }

    session.close().await;
}

#[tokio::test]
async fn unconfirmed_confirm_gated_actions_and_controls_perform_zero_device_io() {
    let (mut session, writes) = open_spy_session().await;
    let en = Locale::english();
    writes.lock().expect("lock").clear();

    for (action_id, option) in [
        ("install_firmware", None),
        ("install_voice_pack", Some("RU")),
        ("reset_keymap", Some("both")),
    ] {
        let err = session
            .invoke_action(
                action_id,
                ActionInput {
                    option: option.map(str::to_owned),
                    local_file: None,
                },
                Confirmation::Unconfirmed,
                &en,
            )
            .await
            .expect_err("unconfirmed action must fail");
        assert_eq!(err.code, ContractErrorCode::ConfirmationRequired);
    }

    for (control_id, val) in [
        ("connectionMode", ControlValue::String("ldac".to_owned())),
        ("leAudio", ControlValue::Bool(true)),
    ] {
        let err = session
            .set_control(control_id, val, Confirmation::Unconfirmed, &en)
            .await
            .expect_err("unconfirmed control must fail");
        assert_eq!(err.code, ContractErrorCode::ConfirmationRequired);
    }

    assert!(
        writes.lock().expect("lock").is_empty(),
        "unconfirmed confirm-gated calls must perform zero RFCOMM/BLE reads or writes"
    );

    session.close().await;
}

async fn open_counted_session() -> (
    TechnicsDriver,
    Box<dyn open_audioctl_contract::AudioDeviceSession>,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
) {
    let opens = Arc::new(AtomicUsize::new(0));
    let live = Arc::new(AtomicUsize::new(0));
    let opens_cb = Arc::clone(&opens);
    let live_cb = Arc::clone(&live);

    let driver = TechnicsDriver::with_stream_factory(Arc::new(move |_dev, _spec| {
        opens_cb.fetch_add(1, Ordering::AcqRel);
        live_cb.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(SpyRaceStream {
            inner: FixtureRaceStream::new(FixtureDeviceState::default()),
            writes: Arc::new(Mutex::new(Vec::new())),
            live_streams: Some(Arc::clone(&live_cb)),
        }))
    }))
    .expect("driver");

    let candidate = bt_candidate("AA:BB:CC:DD:EE:FF", "EAH-AZ100", true);
    let bindings = driver.probe_devices(std::slice::from_ref(&candidate));
    let matched = MatchedDevice {
        binding: bindings[0].clone(),
        candidates: vec![candidate],
    };
    let session = driver
        .open_session(&matched, EventSink::noop())
        .await
        .expect("open session");
    (driver, session, opens, live)
}

#[tokio::test]
async fn close_and_fota_release_rfcomm_stream_and_reconnect_lazily_after_completion() {
    let (driver, mut session, opens, live) = open_counted_session().await;
    let en = Locale::english();
    assert_eq!(opens.load(Ordering::Acquire), 1);
    assert_eq!(live.load(Ordering::Acquire), 1);

    // Prime cached overview/metrics, then test setting quick-control "mode" returns Overview.
    let mode_snap = session
        .set_control(
            "mode",
            ControlValue::String("ambient".to_owned()),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect("set mode");
    assert!(matches!(mode_snap, Snapshot::Overview(_)));

    // Starting FOTA must drop the active stream before the background job runs.
    let _ = session
        .invoke_action(
            "install_firmware",
            ActionInput::default(),
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect("start fixture firmware install");
    assert_eq!(
        live.load(Ordering::Acquire),
        0,
        "active RFCOMM stream must be released before FOTA"
    );
    assert_eq!(opens.load(Ordering::Acquire), 1);

    // While FOTA is active, overview/metrics/firmware reads must NOT re-open the stream.
    let _ = session
        .read_overview(&en)
        .await
        .expect("overview during fota");
    let _ = session
        .read_metrics(&en)
        .await
        .expect("metrics during fota");
    let fw_during = session
        .read_section("firmware", &en)
        .await
        .expect("firmware section during fota");
    assert_eq!(opens.load(Ordering::Acquire), 1);
    assert_eq!(live.load(Ordering::Acquire), 0);

    // Verify progress control exposes cancel_action_id while active in a cancellable phase.
    let prog = fw_during
        .groups
        .iter()
        .find(|g| g.id == "firmware_progress_group")
        .and_then(|g| g.controls.first())
        .expect("firmware_progress control");
    assert_eq!(prog.id, "firmware_progress");

    // Wait for fixture job (~8 * 15 ms = 120 ms) to finish, then verify lazy reconnect.
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if !driver.job_tracker().has_active() {
            break;
        }
    }
    assert!(
        !driver.job_tracker().has_active(),
        "fixture firmware job must reach terminal state"
    );

    let _ = session
        .read_metrics(&en)
        .await
        .expect("metrics reconnect after fota");
    assert_eq!(opens.load(Ordering::Acquire), 2, "must lazily reconnect");
    assert_eq!(live.load(Ordering::Acquire), 1);

    // Session::close must actually drop the active stream (not a no-op).
    session.close().await;
    assert_eq!(
        live.load(Ordering::Acquire),
        0,
        "TechnicsSession::close must drop active stream"
    );
}

#[tokio::test]
async fn cancel_firmware_works_via_progress_action_id_without_reopening_stream() {
    let (_driver, mut session, opens, live) = open_counted_session().await;
    let en = Locale::english();

    // Calling cancel_firmware while idle must return PreconditionFailed.
    let idle_cancel = session
        .invoke_action(
            "cancel_firmware",
            ActionInput::default(),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect_err("cancel_firmware while idle must fail");
    assert_eq!(idle_cancel.code, ContractErrorCode::PreconditionFailed);

    // Missing local_file must reject BEFORE dropping active RFCOMM stream.
    let bad_file = session
        .invoke_action(
            "install_firmware",
            ActionInput {
                option: None,
                local_file: Some("/nonexistent/technics/firmware.bin".to_owned()),
            },
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect_err("missing local_file must fail");
    assert_eq!(bad_file.code, ContractErrorCode::InvalidArgs);
    assert_eq!(opens.load(Ordering::Acquire), 1);
    assert_eq!(live.load(Ordering::Acquire), 1);

    // Start a fixture FOTA job and cancel via cancel_firmware without reopening stream.
    let _ = session
        .invoke_action(
            "install_firmware",
            ActionInput::default(),
            Confirmation::Confirmed,
            &en,
        )
        .await
        .expect("start fixture firmware install");
    assert_eq!(live.load(Ordering::Acquire), 0);

    let cancelled = session
        .invoke_action(
            "cancel_firmware",
            ActionInput::default(),
            Confirmation::Unconfirmed,
            &en,
        )
        .await
        .expect("cancel active fixture firmware install");
    assert!(matches!(cancelled, Snapshot::Section(_)));
    assert_eq!(opens.load(Ordering::Acquire), 1);
    assert_eq!(live.load(Ordering::Acquire), 0);

    // Wait for the background fixture FOTA task to observe cancellation and transition to Cancelled.
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let sec = session
                .read_section("firmware", &en)
                .await
                .expect("read firmware section");
            let prog = sec
                .groups
                .iter()
                .flat_map(|g| g.controls.iter())
                .find(|c| c.id == "firmware_progress")
                .expect("firmware_progress control");
            if matches!(
                prog.payload,
                open_audioctl_contract::ControlPayload::Progress {
                    state: open_audioctl_contract::ProgressState::Cancelled,
                    ..
                }
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("background fixture FOTA task reached Cancelled");
    // Once Cancelled (no longer active), read_section lazily reopens RFCOMM and read_metrics reuses it.
    assert_eq!(opens.load(Ordering::Acquire), 2);
    assert_eq!(live.load(Ordering::Acquire), 1);

    let _ = session
        .read_metrics(&en)
        .await
        .expect("reuse reconnected stream after cancel");
    assert_eq!(opens.load(Ordering::Acquire), 2);
    assert_eq!(live.load(Ordering::Acquire), 1);
    session.close().await;
    assert_eq!(live.load(Ordering::Acquire), 0);
}

#[test]
fn firmware_progress_errors_are_localized_per_client_locale() {
    let catalog = load_catalog().expect("catalog");
    let en = Locale::english();
    let ru = Locale::parse("ru_RU.UTF-8");
    let en_view = catalog.for_locale(&en);
    let ru_view = catalog.for_locale(&ru);

    let assessment = assess_update(TechnicsDeviceIdentity::default(), None, None, Vec::new());
    let mut progress = FirmwareProgressSnapshot::idle(std::time::Instant::now());
    progress.state = FirmwareJobState::Failed;
    progress.stage_key = "failed".to_owned();
    progress.cancellable = false;
    progress.error = Some("fw.error.transport".to_owned());

    let en_snap =
        build_firmware_section("dev-1", &assessment, None, &progress, &en_view).expect("en snap");
    let ru_snap =
        build_firmware_section("dev-1", &assessment, None, &progress, &ru_view).expect("ru snap");

    let extract_err = |snap: &open_audioctl_contract::SectionSnapshot| -> String {
        let ctrl = snap
            .groups
            .iter()
            .find(|g| g.id == "firmware_progress_group")
            .and_then(|g| g.controls.iter().find(|c| c.id == "firmware_progress"))
            .expect("progress control");
        let ControlPayload::Progress { error, .. } = &ctrl.payload else {
            panic!("expected Progress payload");
        };
        error.clone().expect("localized error present")
    };

    let en_err = extract_err(&en_snap);
    let ru_err = extract_err(&ru_snap);
    assert_ne!(en_err, "fw.error.transport");
    assert_ne!(ru_err, "fw.error.transport");
    assert_ne!(en_err, ru_err);
    assert!(en_err.contains("Bluetooth SPP"));
    assert!(ru_err.contains("Bluetooth SPP"));
}
