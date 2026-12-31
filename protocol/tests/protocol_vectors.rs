//! Protocol wire-vector and async duplex RACE tests migrated from legacy Technics modules.

use std::sync::Arc;
use std::time::Duration;

use open_audioctl_airoha::{RACE_TYPE_IND, RACE_TYPE_RESP, encode_race, take_race_frame};
use open_audioctl_technics::protocol::commands::{
    CMD_CHECK_AGENT_CHANNEL, CMD_FIND_ME, CMD_FIX_OUTSIDECTRL, CMD_FIX_VP_SETTINGS,
    CMD_GET_CLIENT_EXISTENCE, CMD_GET_CRADLE_VERSION, CMD_GET_FW_VERSION, CMD_GET_KEYMAP,
    CMD_GET_LANG_REV, CMD_GET_MODEL_ID, CMD_GET_MUSICVIDEO_BUFFER, CMD_GET_OUTSIDE_CTRL,
    CMD_GET_SPATIAL_AUDIO, CMD_GET_WEARING_DETECTION3, CMD_INIT_KEYMAP, CMD_PEQ_GET_GRP_IDX,
    CMD_PEQ_SET_GRP_IDX, CMD_READ_NVKEY, CMD_SET_ASSISTANT, CMD_SET_KEYMAP, CMD_SET_LED_FLASH,
    CMD_SET_OUTSIDE_CTRL, CMD_SET_VP_CONNECTED, CMD_SET_WEARING_DETECTION3, CMD_TWS_GET_BATTERY,
    parse_get_all_data, parse_lang_rev_indication, parse_peq_ui_bands, read_device_identity,
};
use open_audioctl_technics::protocol::other::parse_vp_connected_setting_id;
use open_audioctl_technics::protocol::peq::{
    CMD_DSP_REALTIME_PEQ, CMD_HOSTAUDIO_PEQ_SAVE_STATUS, CMD_NVKEY_RECLAIM, CMD_RELAY_GET_AVA_DST,
    CMD_RELAY_PASS_TO_DST, CMD_WRITE_NVKEY,
};
use open_audioctl_technics::protocol::read::read_eq_state;
use open_audioctl_technics::protocol::write::{
    reset_keymap, write_choice_by_id, write_eq_curve, write_find_me, write_simple_toggle,
    write_vp_connected, write_wearing_field,
};
use open_audioctl_technics::{FindMeTarget, RaceSession, ResetKeymapTarget};
use open_audioctl_transport::mock::MockClock;
use open_audioctl_transport::{BoxFuture, ByteStream, TransportError};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

struct TokioDuplexStream(DuplexStream);

impl ByteStream for TokioDuplexStream {
    fn read<'a>(&'a mut self, buf: &'a mut [u8]) -> BoxFuture<'a, Result<usize, TransportError>> {
        Box::pin(async move {
            self.0
                .read(buf)
                .await
                .map_err(|e| TransportError::Io(e.to_string()))
        })
    }

    fn read_timeout<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        timeout: Duration,
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        Box::pin(async move {
            match tokio::time::timeout(timeout, self.0.read(buf)).await {
                Ok(Ok(n)) => Ok(n),
                Ok(Err(e)) => Err(TransportError::Io(e.to_string())),
                Err(_) => Err(TransportError::Timeout("duplex read timed out".to_owned())),
            }
        })
    }

    fn write_all<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), TransportError>> {
        Box::pin(async move {
            self.0
                .write_all(data)
                .await
                .map_err(|e| TransportError::Io(e.to_string()))
        })
    }

    fn flush(&mut self) -> BoxFuture<'_, Result<(), TransportError>> {
        Box::pin(async move {
            self.0
                .flush()
                .await
                .map_err(|e| TransportError::Io(e.to_string()))
        })
    }
}

fn new_duplex_session(client: DuplexStream) -> RaceSession<TokioDuplexStream> {
    RaceSession::new(TokioDuplexStream(client), Arc::new(MockClock::new()))
}

#[test]
fn encodes_and_decodes_split_and_coalesced_race_frames() {
    let f1 = encode_race(RACE_TYPE_RESP, 0x000A, &[0x00, 0x01, 0x64, 0x64]);
    let f2 = encode_race(RACE_TYPE_IND, 0x0CD6, &[0x00, 0x01, 0x5A]);
    let mut buf = vec![0xFF, 0x00]; // noise before sync
    buf.extend_from_slice(&f1[..4]);
    assert!(take_race_frame(&mut buf).is_none());
    buf.extend_from_slice(&f1[4..]);
    buf.extend_from_slice(&f2);

    let d1 = take_race_frame(&mut buf).expect("frame 1");
    assert_eq!(d1.pkt_type, RACE_TYPE_RESP);
    assert_eq!(d1.race_id, 0x000A);
    assert_eq!(d1.payload, [0x00, 0x01, 0x64, 0x64]);

    let d2 = take_race_frame(&mut buf).expect("frame 2");
    assert_eq!(d2.pkt_type, RACE_TYPE_IND);
    assert_eq!(d2.race_id, 0x0CD6);
    assert_eq!(d2.payload, [0x00, 0x01, 0x5A]);
    assert_eq!(buf, Vec::<u8>::new());
}

#[test]
fn parses_live_captured_get_all_data_and_peq_custom3_curve() {
    let payload = [
        0x00, 0x04, // status=0, count=4
        0x02, 0x00, 0x02, 0x00, 0x0b, // color = 11 (black)
        0x0a, 0x00, 0x04, 0x00, 0x01, 0x64, 0x64, // ANC 100 / ambient 100
        0x40, 0x00, 0x02, 0x00, 0x50, // cradle = 80%
        0x63, 0x00, 0x03, 0x00, 0x00, 0x00, // spatial off / head tracking off
    ];
    let map = parse_get_all_data(&payload).expect("parsed");
    assert_eq!(map.get(&0x0002).map(Vec::as_slice), Some(&[0x00, 0x0b][..]));
    assert_eq!(
        map.get(&0x000A).map(Vec::as_slice),
        Some(&[0x00, 0x01, 0x64, 0x64][..])
    );
    assert_eq!(map.get(&0x0040).map(Vec::as_slice), Some(&[0x00, 0x50][..]));

    // NVKey 0xEF02 (Custom 3: +10 dB @ 110 Hz, +8 dB @ 250 Hz, rest 0 dB).
    let mut nv = vec![0xA7, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00];
    let gains_x100: [i32; 9] = [-500, 1000, 800, 0, 0, 0, 0, 0, 0];
    for g in gains_x100 {
        let mut band = [0u8; 18];
        band[0] = 1;
        band[1] = 2;
        band[6..10].copy_from_slice(&g.to_le_bytes());
        nv.extend_from_slice(&band);
    }
    assert_eq!(parse_peq_ui_bands(&nv), Some([10, 8, 0, 0, 0, 0, 0, 0]));
}

#[tokio::test]
async fn reads_device_identity_mapping_roles_and_stripping_control_bytes() {
    let (client, mut server) = tokio::io::duplex(2048);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 256];
        let mut handled = 0usize;
        while handled < 9 {
            let n = server.read(&mut tmp).await.expect("read");
            assert!(n > 0);
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                handled += 1;
                match frame.race_id {
                    CMD_GET_MODEL_ID => {
                        let resp = encode_race(RACE_TYPE_RESP, CMD_GET_MODEL_ID, &[0, 0xA0, 0x00]);
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_CHECK_AGENT_CHANNEL => {
                        let resp = encode_race(RACE_TYPE_RESP, CMD_CHECK_AGENT_CHANNEL, &[0, 1]);
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_GET_CLIENT_EXISTENCE => {
                        let resp = encode_race(RACE_TYPE_RESP, CMD_GET_CLIENT_EXISTENCE, &[0, 1]);
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_GET_FW_VERSION => {
                        let role = frame.payload.first().copied().unwrap_or(0);
                        let ack = encode_race(RACE_TYPE_RESP, CMD_GET_FW_VERSION, &[0]);
                        let ver: &[u8] = if role == 0 {
                            b"\x01SW1.040\x00\r\n"
                        } else {
                            b"SW1.035\x00"
                        };
                        let mut payload = vec![0, role, u8::try_from(ver.len()).expect("len")];
                        payload.extend_from_slice(ver);
                        let ind = encode_race(RACE_TYPE_IND, CMD_GET_FW_VERSION, &payload);
                        server.write_all(&ack).await.expect("write ack");
                        server.write_all(&ind).await.expect("write ind");
                    }
                    CMD_GET_CRADLE_VERSION => {
                        let resp =
                            encode_race(RACE_TYPE_RESP, CMD_GET_CRADLE_VERSION, b"\x00CS1.012\x00");
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_TWS_GET_BATTERY => {
                        let role = frame.payload.first().copied().unwrap_or(0);
                        let pct = if role == 0 { 85 } else { 72 };
                        let ack = encode_race(RACE_TYPE_RESP, CMD_TWS_GET_BATTERY, &[0]);
                        let ind = encode_race(RACE_TYPE_IND, CMD_TWS_GET_BATTERY, &[0, role, pct]);
                        server.write_all(&ack).await.expect("write ack");
                        server.write_all(&ind).await.expect("write ind");
                    }
                    CMD_GET_LANG_REV => {
                        let ack = encode_race(RACE_TYPE_RESP, CMD_GET_LANG_REV, &[0]);
                        let mut pl = vec![0, 0, 0, 11];
                        pl.extend_from_slice(b"VG_JA_01.00");
                        let ind = encode_race(RACE_TYPE_IND, CMD_GET_LANG_REV, &pl);
                        server.write_all(&ack).await.expect("write ack");
                        server.write_all(&ind).await.expect("write ind");
                    }
                    other => panic!("unexpected RACE cmd 0x{other:04x}"),
                }
            }
        }
    });

    let mut session = new_duplex_session(client);
    let id = read_device_identity(&mut session).await;
    server_task.await.expect("server join");

    assert_eq!(id.model_id, Some(0x00A0));
    assert!(id.is_jp_model());
    assert!(id.agent_is_right);
    assert!(id.partner_exists);
    assert_eq!(id.fw_right.as_deref(), Some("SW1.040"));
    assert_eq!(id.fw_left.as_deref(), Some("SW1.035"));
    assert_eq!(id.cradle_fw.as_deref(), Some("CS1.012"));
    assert_eq!(id.battery_right, Some(85));
    assert_eq!(id.battery_left, Some(72));
}

#[tokio::test]
async fn skips_partner_queries_when_partner_absent() {
    let (client, mut server) = tokio::io::duplex(2048);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 256];
        let mut handled = 0usize;
        while handled < 7 {
            let n = server.read(&mut tmp).await.expect("read");
            assert!(n > 0);
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                handled += 1;
                match frame.race_id {
                    CMD_GET_MODEL_ID => {
                        let resp = encode_race(RACE_TYPE_RESP, CMD_GET_MODEL_ID, &[0, 0xA1, 0x00]);
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_CHECK_AGENT_CHANNEL => {
                        let resp = encode_race(RACE_TYPE_RESP, CMD_CHECK_AGENT_CHANNEL, &[0, 0]);
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_GET_CLIENT_EXISTENCE => {
                        let resp = encode_race(RACE_TYPE_RESP, CMD_GET_CLIENT_EXISTENCE, &[0, 0]);
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_GET_FW_VERSION => {
                        assert_eq!(frame.payload, [0]);
                        let ack = encode_race(RACE_TYPE_RESP, CMD_GET_FW_VERSION, &[0]);
                        let mut payload = vec![0, 0, 7];
                        payload.extend_from_slice(b"SW1.035");
                        let ind = encode_race(RACE_TYPE_IND, CMD_GET_FW_VERSION, &payload);
                        server.write_all(&ack).await.expect("write ack");
                        server.write_all(&ind).await.expect("write ind");
                    }
                    CMD_GET_CRADLE_VERSION => {
                        let resp = encode_race(RACE_TYPE_RESP, CMD_GET_CRADLE_VERSION, &[1]);
                        server.write_all(&resp).await.expect("write");
                    }
                    CMD_TWS_GET_BATTERY => {
                        assert_eq!(frame.payload, [0]);
                        let ack = encode_race(RACE_TYPE_RESP, CMD_TWS_GET_BATTERY, &[0]);
                        let ind = encode_race(RACE_TYPE_IND, CMD_TWS_GET_BATTERY, &[0, 0, 90]);
                        server.write_all(&ack).await.expect("write ack");
                        server.write_all(&ind).await.expect("write ind");
                    }
                    CMD_GET_LANG_REV => {
                        let ack = encode_race(RACE_TYPE_RESP, CMD_GET_LANG_REV, &[0]);
                        let mut pl = vec![0, 0, 1, 11];
                        pl.extend_from_slice(b"VG_EN_01.00");
                        let ind = encode_race(RACE_TYPE_IND, CMD_GET_LANG_REV, &pl);
                        server.write_all(&ack).await.expect("write ack");
                        server.write_all(&ind).await.expect("write ind");
                    }
                    other => panic!("unexpected RACE cmd 0x{other:04x}"),
                }
            }
        }
    });

    let mut session = new_duplex_session(client);
    let id = read_device_identity(&mut session).await;
    server_task.await.expect("server join");

    assert_eq!(id.model_id, Some(0x00A1));
    assert!(!id.is_jp_model());
    assert!(!id.agent_is_right);
    assert!(!id.partner_exists);
    assert_eq!(id.fw_left.as_deref(), Some("SW1.035"));
    assert_eq!(id.fw_right, None);
    assert_eq!(id.cradle_fw, None);
    assert_eq!(id.battery_left, Some(90));
    assert_eq!(id.battery_right, None);
}

#[tokio::test]
async fn set_mode_preserves_levels_and_commits_with_fix_outside_ctrl() {
    let (client, mut server) = tokio::io::duplex(1024);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 256];
        let mut seen = Vec::new();
        while seen.len() < 3 {
            let n = server.read(&mut tmp).await.expect("read");
            assert!(n > 0);
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                seen.push((frame.race_id, frame.payload.clone()));
                let resp = match frame.race_id {
                    CMD_GET_OUTSIDE_CTRL => {
                        encode_race(RACE_TYPE_RESP, CMD_GET_OUTSIDE_CTRL, &[0, 1, 88, 72])
                    }
                    CMD_SET_OUTSIDE_CTRL => encode_race(RACE_TYPE_RESP, CMD_SET_OUTSIDE_CTRL, &[0]),
                    CMD_FIX_OUTSIDECTRL => encode_race(RACE_TYPE_RESP, CMD_FIX_OUTSIDECTRL, &[0]),
                    other => panic!("unexpected cmd 0x{other:04x}"),
                };
                server.write_all(&resp).await.expect("write");
            }
        }
        seen
    });

    let mut session = new_duplex_session(client);
    write_choice_by_id(&mut session, "mode", "ambient")
        .await
        .expect("set mode");

    let seen = server_task.await.expect("server join");
    assert_eq!(
        seen,
        vec![
            (CMD_GET_OUTSIDE_CTRL, vec![]),
            (CMD_SET_OUTSIDE_CTRL, vec![2, 88, 72]),
            (CMD_FIX_OUTSIDECTRL, vec![]),
        ]
    );
}

#[tokio::test]
async fn eq_preset_and_custom3_curve_read_and_write() {
    let (client, mut server) = tokio::io::duplex(2048);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 256];
        let mut count = 0;
        while count < 4 {
            let n = server.read(&mut tmp).await.expect("read");
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                count += 1;
                let resp = match frame.race_id {
                    CMD_PEQ_SET_GRP_IDX => {
                        assert_eq!(frame.payload, [0x00, 0x00, 11]);
                        encode_race(RACE_TYPE_RESP, CMD_PEQ_SET_GRP_IDX, &[0, 0, 0])
                    }
                    CMD_PEQ_GET_GRP_IDX => {
                        encode_race(RACE_TYPE_RESP, CMD_PEQ_GET_GRP_IDX, &[0, 0, 0, 11])
                    }
                    CMD_READ_NVKEY => {
                        assert_eq!(frame.payload, [0x02, 0xEF, 0x00, 0x01]);
                        let mut nv = vec![0xA7, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00];
                        for g in [-500i32, 1000, 800, 0, 0, 0, 0, 0, 0] {
                            let mut band = [0u8; 18];
                            band[6..10].copy_from_slice(&g.to_le_bytes());
                            nv.extend_from_slice(&band);
                        }
                        encode_race(RACE_TYPE_RESP, CMD_READ_NVKEY, &nv)
                    }
                    open_audioctl_technics::protocol::commands::CMD_GET_ALL_DATA => {
                        let mut out = vec![0, 2];
                        out.extend_from_slice(&CMD_GET_SPATIAL_AUDIO.to_le_bytes());
                        out.extend_from_slice(&[3, 0, 0, 0]);
                        out.extend_from_slice(&CMD_GET_MUSICVIDEO_BUFFER.to_le_bytes());
                        out.extend_from_slice(&[2, 0, 0]);
                        encode_race(
                            RACE_TYPE_RESP,
                            open_audioctl_technics::protocol::commands::CMD_GET_ALL_DATA,
                            &out,
                        )
                    }
                    other => panic!("unexpected cmd 0x{other:04x}"),
                };
                server.write_all(&resp).await.expect("write");
            }
        }
    });

    let mut session = new_duplex_session(client);
    write_choice_by_id(&mut session, "eqPreset", "custom3")
        .await
        .expect("set eqPreset");
    let eq = read_eq_state(&mut session).await.expect("read eq");
    assert_eq!(eq.preset, "custom3");
    assert!(eq.custom_slot.is_some());
    assert_eq!(eq.bands, [10, 8, 0, 0, 0, 0, 0, 0]);
    assert_eq!(eq.curve_revision(), "custom3:10,8,0,0,0,0,0,0");
    server_task.await.expect("server join");
}

#[tokio::test]
async fn writes_custom_eq_curve_to_agent_and_aws_partner_with_out_of_order_relay() {
    let (client, mut server) = tokio::io::duplex(8192);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 2048];
        let mut seen_ids = Vec::new();
        while seen_ids.len() < 13 {
            let n = server.read(&mut tmp).await.expect("read");
            assert!(n > 0);
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                seen_ids.push(frame.race_id);
                match frame.race_id {
                    CMD_PEQ_GET_GRP_IDX => {
                        let r = encode_race(RACE_TYPE_RESP, CMD_PEQ_GET_GRP_IDX, &[0, 0, 0, 11]);
                        server.write_all(&r).await.expect("write");
                    }
                    CMD_DSP_REALTIME_PEQ => {
                        assert_eq!(frame.payload.len(), 765);
                        let r = encode_race(RACE_TYPE_RESP, CMD_DSP_REALTIME_PEQ, &[0]);
                        server.write_all(&r).await.expect("write");
                    }
                    CMD_NVKEY_RECLAIM => {
                        let r = encode_race(RACE_TYPE_RESP, CMD_NVKEY_RECLAIM, &[1]);
                        server.write_all(&r).await.expect("write");
                    }
                    CMD_WRITE_NVKEY => {
                        let nv = u16::from_le_bytes([frame.payload[0], frame.payload[1]]);
                        assert!(nv == 0xE42E || nv == 0xEF02);
                        let r = encode_race(RACE_TYPE_RESP, CMD_WRITE_NVKEY, &[0]);
                        server.write_all(&r).await.expect("write");
                    }
                    CMD_HOSTAUDIO_PEQ_SAVE_STATUS => {
                        assert_eq!(frame.payload, [0x00, 0x2E, 0xE4]);
                        let r = encode_race(RACE_TYPE_RESP, CMD_HOSTAUDIO_PEQ_SAVE_STATUS, &[0]);
                        server.write_all(&r).await.expect("write");
                    }
                    CMD_RELAY_GET_AVA_DST => {
                        let r = encode_race(RACE_TYPE_RESP, CMD_RELAY_GET_AVA_DST, &[0x05, 0x04]);
                        server.write_all(&r).await.expect("write");
                    }
                    CMD_RELAY_PASS_TO_DST => {
                        let ack = encode_race(RACE_TYPE_RESP, CMD_RELAY_PASS_TO_DST, &[0]);
                        let inner_id = u16::from_le_bytes([frame.payload[6], frame.payload[7]]);
                        let inner_resp = encode_race(
                            RACE_TYPE_RESP,
                            inner_id,
                            &[u8::from(inner_id == CMD_NVKEY_RECLAIM)],
                        );
                        let mut ind_pl = vec![0x05, 0x04];
                        ind_pl.extend_from_slice(&inner_resp);
                        let ind = encode_race(RACE_TYPE_IND, CMD_RELAY_PASS_TO_DST, &ind_pl);
                        // Send 0x5D indication BEFORE 0x5B ack to verify out-of-order relay resilience.
                        server.write_all(&ind).await.expect("ind");
                        server.write_all(&ack).await.expect("ack");
                    }
                    other => panic!("unexpected cmd 0x{other:04x}"),
                }
            }
        }
        seen_ids
    });

    let mut session = new_duplex_session(client);
    write_eq_curve(&mut session, Some("custom3"), &[10, 8, 0, 0, 0, 0, 0, 0])
        .await
        .expect("write eqCurve");
    let seen = server_task.await.expect("server join");
    assert_eq!(
        seen.iter()
            .filter(|&&id| id == CMD_RELAY_PASS_TO_DST)
            .count(),
        5
    );
}

#[tokio::test]
async fn writes_led_flash_assistant_and_keymap_preserving_other_gestures() {
    let (client, mut server) = tokio::io::duplex(2048);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 256];
        let mut written_keymap = None;
        let mut count = 0;
        while count < 4 {
            let n = server.read(&mut tmp).await.expect("read");
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                count += 1;
                match frame.race_id {
                    CMD_SET_LED_FLASH => {
                        assert_eq!(frame.payload, [0]);
                        server
                            .write_all(&encode_race(RACE_TYPE_RESP, CMD_SET_LED_FLASH, &[0]))
                            .await
                            .expect("w");
                    }
                    CMD_SET_ASSISTANT => {
                        assert_eq!(frame.payload, [1]);
                        server
                            .write_all(&encode_race(RACE_TYPE_RESP, CMD_SET_ASSISTANT, &[0]))
                            .await
                            .expect("w");
                    }
                    CMD_GET_KEYMAP => {
                        assert_eq!(frame.payload, [1, 0]);
                        let ack = encode_race(RACE_TYPE_RESP, CMD_GET_KEYMAP, &[0]);
                        let ind = encode_race(
                            RACE_TYPE_IND,
                            CMD_GET_KEYMAP,
                            &[0, 1, 0, 16, 18, 17, 35, 48, 0, 0, 49, 0, 65, 66, 64],
                        );
                        server.write_all(&ack).await.expect("ack");
                        server.write_all(&ind).await.expect("ind");
                    }
                    CMD_SET_KEYMAP => {
                        written_keymap = Some(frame.payload.clone());
                        let ack = encode_race(RACE_TYPE_RESP, CMD_SET_KEYMAP, &[0]);
                        let ind = encode_race(RACE_TYPE_IND, CMD_SET_KEYMAP, &[0, 1]);
                        server.write_all(&ack).await.expect("ack");
                        server.write_all(&ind).await.expect("ind");
                    }
                    other => panic!("unexpected cmd 0x{other:04x}"),
                }
            }
        }
        written_keymap
    });

    let mut session = new_duplex_session(client);
    write_simple_toggle(&mut session, "ledFlash", false)
        .await
        .expect("led");
    write_choice_by_id(&mut session, "voiceAssistant", "device")
        .await
        .expect("va");
    write_choice_by_id(&mut session, "touchRightDouble", "vol_up")
        .await
        .expect("km");
    let km = server_task.await.expect("join").expect("keymap written");
    assert_eq!(km, vec![1, 0, 16, 20, 17, 35, 48, 0, 0, 49, 0, 65, 66, 64]);
}

#[tokio::test]
async fn writes_find_me_per_side_reset_keymap_and_vp_connected() {
    let (client, mut server) = tokio::io::duplex(2048);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 256];
        let mut seen = Vec::new();
        while seen.len() < 6 {
            let n = server.read(&mut tmp).await.expect("read");
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                seen.push((frame.race_id, frame.payload.clone()));
                match frame.race_id {
                    CMD_CHECK_AGENT_CHANNEL => {
                        server
                            .write_all(&encode_race(
                                RACE_TYPE_RESP,
                                CMD_CHECK_AGENT_CHANNEL,
                                &[0, 1],
                            ))
                            .await
                            .expect("w");
                    }
                    CMD_FIND_ME => {
                        server
                            .write_all(&encode_race(RACE_TYPE_RESP, CMD_FIND_ME, &[0]))
                            .await
                            .expect("w");
                    }
                    CMD_INIT_KEYMAP => {
                        let side = frame.payload[0];
                        server
                            .write_all(&encode_race(RACE_TYPE_RESP, CMD_INIT_KEYMAP, &[0]))
                            .await
                            .expect("ack");
                        server
                            .write_all(&encode_race(RACE_TYPE_IND, CMD_INIT_KEYMAP, &[0, side]))
                            .await
                            .expect("ind");
                    }
                    CMD_SET_VP_CONNECTED => {
                        server
                            .write_all(&encode_race(RACE_TYPE_RESP, CMD_SET_VP_CONNECTED, &[0]))
                            .await
                            .expect("w");
                    }
                    CMD_FIX_VP_SETTINGS => {
                        server
                            .write_all(&encode_race(RACE_TYPE_RESP, CMD_FIX_VP_SETTINGS, &[0]))
                            .await
                            .expect("w");
                    }
                    other => panic!("unexpected cmd 0x{other:04x}"),
                }
            }
        }
        seen
    });

    let mut session = new_duplex_session(client);
    write_find_me(&mut session, FindMeTarget::Left)
        .await
        .expect("fm");
    reset_keymap(&mut session, ResetKeymapTarget::Both)
        .await
        .expect("rk");
    let mac = parse_vp_connected_setting_id("vpConnected.4C23381B3AF0").expect("mac");
    write_vp_connected(&mut session, mac, "computer")
        .await
        .expect("vpc");

    let seen = server_task.await.expect("join");
    assert_eq!(seen[1], (CMD_FIND_ME, vec![1, 1, 1]));
    assert_eq!(seen[2], (CMD_INIT_KEYMAP, vec![0, 0]));
    assert_eq!(seen[3], (CMD_INIT_KEYMAP, vec![1, 0]));
    assert_eq!(
        seen[4],
        (
            CMD_SET_VP_CONNECTED,
            vec![0xF0, 0x3A, 0x1B, 0x38, 0x23, 0x4C, 3]
        )
    );
    assert_eq!(seen[5], (CMD_FIX_VP_SETTINGS, vec![]));
}

#[tokio::test]
async fn wearing_settings_always_send_on_byte_and_preserve_siblings() {
    let (client, mut server) = tokio::io::duplex(1024);
    let server_task = tokio::spawn(async move {
        let mut rx = Vec::new();
        let mut tmp = [0u8; 256];
        let mut seen = Vec::new();
        while seen.len() < 2 {
            let n = server.read(&mut tmp).await.expect("read");
            rx.extend_from_slice(&tmp[..n]);
            while let Some(frame) = take_race_frame(&mut rx) {
                seen.push((frame.race_id, frame.payload.clone()));
                let resp = match frame.race_id {
                    CMD_GET_WEARING_DETECTION3 => {
                        encode_race(RACE_TYPE_RESP, CMD_GET_WEARING_DETECTION3, &[0, 0, 1, 0, 1])
                    }
                    CMD_SET_WEARING_DETECTION3 => {
                        encode_race(RACE_TYPE_RESP, CMD_SET_WEARING_DETECTION3, &[0])
                    }
                    other => panic!("unexpected cmd 0x{other:04x}"),
                };
                server.write_all(&resp).await.expect("write");
            }
        }
        seen
    });

    let mut session = new_duplex_session(client);
    write_wearing_field(&mut session, "wearingPause", false)
        .await
        .expect("set wearingPause");
    let seen = server_task.await.expect("server join");
    assert_eq!(
        seen,
        vec![
            (CMD_GET_WEARING_DETECTION3, vec![]),
            (CMD_SET_WEARING_DETECTION3, vec![1, 0, 0, 1]),
        ]
    );
}

#[test]
fn parses_lang_rev_indication_by_version_prefix_with_english_companion() {
    let mut pl = vec![0x00, 0x00, 0x00, 11];
    pl.extend_from_slice(b"VG_JA_01.04");
    assert_eq!(
        parse_lang_rev_indication(&pl).as_deref(),
        Some("日本語 · Japanese (VG_JA_01.04)")
    );
}
