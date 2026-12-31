//! End-to-end `DriverRpc v1` stdio integration and conformance tests for `open-audioctl-driver-technics`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use open_audioctl_conformance::{
    validate_device_snapshot_json, validate_metrics_json, validate_rpc_event_json,
    validate_rpc_response_json, validate_section_snapshot_json, verify_stdio_driver_conformance,
};
use open_audioctl_contract::{
    ContractErrorCode, ControlPayload, DeviceKind, DiscoveredDevice, DiscoveredTransport,
    DriverModelSummary, MetricState, RpcEvent, RpcMethod, RpcResponse, RpcResult,
};
use open_audioctl_technics::TECHNICS_CUSTOM_UUID;
use serde_json::{Value, json};

const MANIFEST_TOML: &str = include_str!("../../manifest.toml");

fn bt_candidate(address: &str, name: &str) -> DiscoveredDevice {
    DiscoveredDevice {
        endpoint_id: format!("bt:{address}"),
        transport: DiscoveredTransport::Bluetooth {
            address: address.to_owned(),
            name: name.to_owned(),
            alias: Some(name.to_owned()),
            modalias: None,
            uuids: vec![TECHNICS_CUSTOM_UUID.to_owned()],
            company_ids: Vec::new(),
            connected: true,
            paired: true,
            blocked: false,
            battery_percent: Some(85),
        },
    }
}

fn spawn_technics_bin(args: &[&str]) -> std::process::Child {
    let bin = env!("CARGO_BIN_EXE_open-audioctl-driver-technics");
    Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn open-audioctl-driver-technics")
}

fn call_rpc(
    stdin: &mut impl Write,
    reader: &mut impl BufRead,
    req: &Value,
) -> (RpcResponse, Vec<RpcEvent>) {
    writeln!(stdin, "{req}").expect("write rpc request");
    stdin.flush().expect("flush rpc stdin");

    let mut events = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read rpc stdout");
        assert!(n > 0, "driver closed stdout before replying to {req}");
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: Value = serde_json::from_str(trimmed).expect("valid json line");
        if val.get("event").is_some() {
            let ev = validate_rpc_event_json(&val).expect("valid RpcEvent");
            events.push(ev);
            continue;
        }
        let resp = validate_rpc_response_json(&val).expect("valid RpcResponse");
        return (resp, events);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies full end-to-end DriverRpc v1 stdio lifecycle, PEQ revisions, separate firmware/VP actions, and confirm gates"
)]
fn driver_binary_speaks_driver_rpc_v1_end_to_end() {
    let mut child = spawn_technics_bin(&["--fixture-dir", "."]);
    let mut stdin = child.stdin.take().expect("stdin");
    let mut reader = BufReader::new(child.stdout.take().expect("stdout"));

    // 1. hello
    let (hello_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({"rpcVersion": "1.0", "id": 1, "method": "hello", "params": {}}),
    );
    let RpcResult::Hello(hello) = hello_resp
        .into_result_for(RpcMethod::Hello)
        .expect("hello ok")
    else {
        panic!("expected HelloResult");
    };
    assert_eq!(hello.driver_id, "technics");
    assert_eq!(hello.rpc_version, "1.0");

    // 2. probe
    let cand = bt_candidate("AA:BB:CC:DD:EE:FF", "Technics EAH-AZ100");
    let (probe_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 2,
            "method": "probe",
            "params": {"candidates": [cand]}
        }),
    );
    let RpcResult::Probe(probed) = probe_resp
        .into_result_for(RpcMethod::Probe)
        .expect("probe ok")
    else {
        panic!("expected ProbeResult");
    };
    assert_eq!(probed.devices.len(), 1);
    let dev_id = probed.devices[0].descriptor.id.clone();

    // 3. Locale fallback: ru_RU.UTF-8 -> ru, zz_ZZ -> en
    let (ov_ru_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 3,
            "method": "get_overview",
            "params": {"deviceId": dev_id, "locale": "ru_RU.UTF-8"}
        }),
    );
    let ov_ru = validate_device_snapshot_json(ov_ru_resp.result.as_ref().expect("ru overview"))
        .expect("ru overview schema");
    assert_eq!(ov_ru.locale, "ru");
    assert_eq!(ov_ru.primary_choice_id.as_deref(), Some("mode"));
    let sec_ids: Vec<&str> = ov_ru.sections.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        sec_ids,
        vec!["noise", "eq", "controls", "voice", "device", "firmware"]
    );

    let (ov_zz_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 4,
            "method": "get_overview",
            "params": {"deviceId": dev_id, "locale": "zz_ZZ"}
        }),
    );
    let ov_zz = validate_device_snapshot_json(ov_zz_resp.result.as_ref().expect("zz overview"))
        .expect("zz overview schema");
    assert_eq!(ov_zz.locale, "en");

    // 4. read_metrics (L/R/Case + charging field)
    let (metrics_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 5,
            "method": "read_metrics",
            "params": {"deviceId": dev_id, "locale": "en"}
        }),
    );
    let metrics = validate_metrics_json(
        metrics_resp
            .result
            .as_ref()
            .expect("metrics")
            .get("metrics")
            .expect("metrics array"),
    )
    .expect("valid metrics");
    assert_eq!(metrics.len(), 3);
    for m in &metrics {
        assert_eq!(m.state, MetricState::Normal);
        assert_eq!(m.charging, Some(false));
    }

    // 5. EQ curve revision enforcement + custom3 write + read-only on non-custom preset
    let (eq_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 6,
            "method": "read_section",
            "params": {"deviceId": dev_id, "sectionId": "eq", "locale": "en"}
        }),
    );
    let eq_snap = validate_section_snapshot_json(eq_resp.result.as_ref().expect("eq"))
        .expect("valid eq snapshot");
    let curve = eq_snap
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "eqCurve")
        .expect("eqCurve");
    assert!(curve.writable, "custom3 preset must make eqCurve writable");
    let ControlPayload::Curve { revision, .. } = &curve.payload else {
        panic!("expected Curve");
    };
    assert_eq!(revision, "custom3:10,8,0,0,0,0,0,0");

    // Stale revision -> PRECONDITION_FAILED
    let (stale_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 7,
            "method": "set_control",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": false,
                "controlId": "eqCurve",
                "value": {
                    "revision": "custom3:0,0,0,0,0,0,0,0",
                    "bands": [
                        {"id": "110", "value": 4}, {"id": "250", "value": 2},
                        {"id": "500", "value": 0}, {"id": "1000", "value": 0},
                        {"id": "2500", "value": 0}, {"id": "4000", "value": 1},
                        {"id": "8000", "value": 2}, {"id": "12000", "value": 3}
                    ]
                }
            }
        }),
    );
    assert_eq!(
        stale_resp.error.expect("stale error").code,
        ContractErrorCode::PreconditionFailed
    );

    // Matching revision -> succeeds and updates revision
    let (ok_curve_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 8,
            "method": "set_control",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": false,
                "controlId": "eqCurve",
                "value": {
                    "revision": revision,
                    "bands": [
                        {"id": "110", "value": 4}, {"id": "250", "value": 2},
                        {"id": "500", "value": 0}, {"id": "1000", "value": 0},
                        {"id": "2500", "value": 0}, {"id": "4000", "value": 1},
                        {"id": "8000", "value": 2}, {"id": "12000", "value": 3}
                    ]
                }
            }
        }),
    );
    let eq_updated =
        validate_section_snapshot_json(ok_curve_resp.result.as_ref().expect("eq updated"))
            .expect("valid updated eq");
    let updated_curve = eq_updated
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "eqCurve")
        .expect("eqCurve");
    let ControlPayload::Curve {
        revision: new_rev, ..
    } = &updated_curve.payload
    else {
        panic!("expected Curve");
    };
    assert_eq!(new_rev, "custom3:4,2,0,0,0,1,2,3");

    // Switch eqPreset to "direct" -> eqCurve becomes read-only
    let (direct_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 9,
            "method": "set_control",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": false,
                "controlId": "eqPreset",
                "value": "direct"
            }
        }),
    );
    let eq_direct = validate_section_snapshot_json(direct_resp.result.as_ref().expect("eq direct"))
        .expect("valid direct eq");
    let direct_curve = eq_direct
        .groups
        .iter()
        .flat_map(|g| g.controls.iter())
        .find(|c| c.id == "eqCurve")
        .expect("eqCurve");
    assert!(
        !direct_curve.writable,
        "direct preset must make eqCurve read-only"
    );

    // 5b. Quick-control "mode" write returns DeviceSnapshot (Overview) rather than SectionSnapshot.
    let (mode_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 90,
            "method": "set_control",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": false,
                "controlId": "mode",
                "value": "ambient"
            }
        }),
    );
    let mode_ov = validate_device_snapshot_json(mode_resp.result.as_ref().expect("mode overview"))
        .expect("mode write must return valid DeviceSnapshot (Overview)");
    let mode_ctrl = mode_ov
        .quick_controls
        .iter()
        .find(|c| c.id == "mode")
        .expect("mode quick control");
    assert!(matches!(
        &mode_ctrl.payload,
        ControlPayload::Choice { value, .. } if value == "ambient"
    ));

    // 6. Firmware section: SEPARATE firmware_update and voice_pack_update groups & actions, CJK+English labels, zero `voice:` prefix
    let (fw_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 10,
            "method": "read_section",
            "params": {"deviceId": dev_id, "sectionId": "firmware", "locale": "en"}
        }),
    );
    let fw_snap = validate_section_snapshot_json(fw_resp.result.as_ref().expect("firmware"))
        .expect("valid firmware snapshot");
    let fw_group = fw_snap
        .groups
        .iter()
        .find(|g| g.id == "firmware_update")
        .expect("separate firmware_update group");
    let vp_group = fw_snap
        .groups
        .iter()
        .find(|g| g.id == "voice_pack_update")
        .expect("separate voice_pack_update group");
    let prog_group = fw_snap
        .groups
        .iter()
        .find(|g| g.id == "firmware_progress_group")
        .expect("distinct firmware_progress_group id");
    assert_eq!(prog_group.controls.len(), 1);
    assert_eq!(prog_group.controls[0].id, "firmware_progress");
    assert!(
        fw_snap
            .groups
            .iter()
            .flat_map(|g| g.controls.iter())
            .all(|c| c.id != "cancel_firmware"),
        "cancel_firmware must not be duplicated as a separate Action control"
    );

    let install_fw = fw_group
        .controls
        .iter()
        .find(|c| c.id == "install_firmware")
        .expect("install_firmware action");
    assert!(install_fw.confirm.is_some());
    assert!(matches!(
        install_fw.payload,
        ControlPayload::Action {
            accepts_local_file: Some(true),
            options: None,
            ..
        }
    ));

    let install_vp = vp_group
        .controls
        .iter()
        .find(|c| c.id == "install_voice_pack")
        .expect("install_voice_pack action");
    assert!(install_vp.confirm.is_some());
    let ControlPayload::Action {
        options: Some(vp_opts),
        ..
    } = &install_vp.payload
    else {
        panic!("expected install_voice_pack with options");
    };
    assert_eq!(vp_opts[0].value, "RU");
    assert_eq!(vp_opts[1].value, "EN");
    assert_eq!(vp_opts[2].value, "JA");
    assert!(
        vp_opts.iter().all(|o| !o.value.starts_with("voice:")),
        "voice pack options must use clean language codes without legacy voice: prefix"
    );
    assert!(
        vp_opts
            .iter()
            .find(|o| o.value == "JA")
            .expect("JA")
            .label
            .contains("Japanese")
    );
    assert!(
        vp_opts
            .iter()
            .find(|o| o.value == "CMN")
            .expect("CMN")
            .label
            .contains("Chinese")
    );

    // Unconfirmed install_voice_pack -> CONFIRMATION_REQUIRED
    let (unconf_vp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 11,
            "method": "invoke_action",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": false,
                "actionId": "install_voice_pack",
                "args": {"option": "RU"}
            }
        }),
    );
    assert_eq!(
        unconf_vp.error.expect("confirm err").code,
        ContractErrorCode::ConfirmationRequired
    );

    // Unconfirmed install_firmware -> CONFIRMATION_REQUIRED
    let (unconf_fw, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 12,
            "method": "invoke_action",
            "params": {
                "deviceId": dev_id,
                "locale": "en",
                "confirmed": false,
                "actionId": "install_firmware",
                "args": {}
            }
        }),
    );
    assert_eq!(
        unconf_fw.error.expect("confirm err").code,
        ContractErrorCode::ConfirmationRequired
    );

    // Clean close & shutdown
    let (close_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({
            "rpcVersion": "1.0",
            "id": 13,
            "method": "close_session",
            "params": {"deviceId": dev_id}
        }),
    );
    assert!(close_resp.error.is_none());

    let (bye_resp, _) = call_rpc(
        &mut stdin,
        &mut reader,
        &json!({"rpcVersion": "1.0", "id": 14, "method": "shutdown", "params": {}}),
    );
    assert!(bye_resp.error.is_none());

    drop(stdin);
    let status = child.wait().expect("wait child");
    assert!(status.success());
}

#[test]
fn stdio_conformance_verifier_passes_against_compiled_binary() {
    let bin = Path::new(env!("CARGO_BIN_EXE_open-audioctl-driver-technics"));
    let candidates = vec![bt_candidate("AA:BB:CC:DD:EE:FF", "Technics EAH-AZ100")];
    let extra_args = vec!["--fixture-dir".to_owned(), ".".to_owned()];
    verify_stdio_driver_conformance(MANIFEST_TOML, Some(bin), &extra_args, &candidates)
        .expect("compiled technics driver binary must pass stdio conformance suite");
}

#[test]
fn offline_cli_models_and_mode_dry_run_work_without_hardware() {
    let bin = env!("CARGO_BIN_EXE_open-audioctl-driver-technics");

    let out = Command::new(bin)
        .args(["models", "--json"])
        .output()
        .expect("run models --json");
    assert!(out.status.success());
    let models: Vec<DriverModelSummary> =
        serde_json::from_slice(&out.stdout).expect("valid Vec<DriverModelSummary> JSON");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].driver_id, "technics");
    assert_eq!(models[0].vendor, "technics");
    assert_eq!(models[0].slug, "eah-az100");
    assert_eq!(models[0].kind, DeviceKind::Earbuds);
    assert_eq!(
        models[0].transports,
        vec!["bluetooth-rfcomm".to_owned(), "bluetooth-ble".to_owned()]
    );
    assert!(!models[0].supports_mode_dry_run);

    let dry = Command::new(bin)
        .args(["mode-dry-run", "anc", "--json"])
        .output()
        .expect("run mode-dry-run");
    assert!(!dry.status.success());
    assert_eq!(dry.status.code(), Some(2));
}
