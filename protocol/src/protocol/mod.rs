//! OS-agnostic Airoha/Panasonic RACE session, BLE GATT byte-stream bridge, and command modules.

pub mod commands;
pub mod fixture;
pub mod keymap;
pub mod other;
pub mod peq;
pub mod read;
pub mod write;

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use open_audioctl_airoha::{
    RACE_TYPE_CMD_EXPECT_RESP, RACE_TYPE_IND, RACE_TYPE_RESP, RaceFrame, encode_race,
    take_race_frame,
};
use open_audioctl_transport::{
    BleGattTransport, BleWriteMode, BoxFuture, ByteStream, Clock, RfcommConnector, TransportError,
};

use crate::models::{
    AIROHA_BLE_NOTIFY_UUID, AIROHA_BLE_WRITE_UUID, RFCOMM_RETRY_DELAYS_MS, TECHNICS_RFCOMM_CHANNEL,
};

const IO_TIMEOUT: Duration = Duration::from_secs(5);
const BLE_WRITE_CHUNK_MAX: usize = 240;

/// Error returned by Technics RACE protocol operations.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TechnicsError {
    /// Invalid arguments or unsupported enum value.
    InvalidArgs(String),
    /// Underlying RFCOMM or BLE GATT transport error.
    Transport(String),
    /// Response or I/O deadline elapsed.
    Timeout(&'static str),
    /// Malformed frame or non-zero RACE status returned by hardware.
    Protocol(String),
}

impl fmt::Display for TechnicsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgs(msg) | Self::Transport(msg) | Self::Protocol(msg) => f.write_str(msg),
            Self::Timeout(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for TechnicsError {}

impl From<TransportError> for TechnicsError {
    fn from(err: TransportError) -> Self {
        match err {
            TransportError::Timeout(_) => Self::Timeout("technics transport timed out"),
            TransportError::Protocol(msg) => Self::Protocol(msg),
            other => Self::Transport(other.to_string()),
        }
    }
}

/// Returns `true` when an RFCOMM connection error indicates missing Classic SPP support
/// (`EBADE` = 52 or `EPROTONOSUPPORT` = 93 on Linux) so the caller should fail fast to BLE GATT.
#[must_use]
pub fn is_early_ble_fallback_error(err: &TransportError) -> bool {
    let msg = err.to_string();
    msg.contains("os error 52")
        || msg.contains("os error 93")
        || msg.contains("Invalid exchange")
        || msg.contains("Protocol not supported")
}

/// Streaming [`ByteStream`] adapter over Airoha BLE GATT RACE characteristics
/// (`43484152-2dab-3241/3141`).
pub struct BleGattByteStream<T> {
    gatt: T,
    rx_queue: VecDeque<u8>,
}

impl<T: BleGattTransport> BleGattByteStream<T> {
    /// Subscribe to notifications on [`AIROHA_BLE_NOTIFY_UUID`] before the first write and
    /// wrap `gatt` as a [`ByteStream`].
    ///
    /// # Errors
    ///
    /// Returns [`TransportError`] if GATT notification subscription fails.
    pub async fn connect(mut gatt: T) -> Result<Self, TransportError> {
        gatt.subscribe(AIROHA_BLE_NOTIFY_UUID).await?;
        Ok(Self {
            gatt,
            rx_queue: VecDeque::with_capacity(512),
        })
    }

    /// Consume the adapter and return the underlying [`BleGattTransport`].
    #[must_use]
    pub fn into_inner(self) -> T {
        self.gatt
    }
}

impl<T: BleGattTransport> ByteStream for BleGattByteStream<T> {
    fn read<'a>(&'a mut self, buf: &'a mut [u8]) -> BoxFuture<'a, Result<usize, TransportError>> {
        self.read_timeout(buf, IO_TIMEOUT)
    }

    fn read_timeout<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        timeout: Duration,
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        Box::pin(async move {
            if buf.is_empty() {
                return Ok(0);
            }
            if self.rx_queue.is_empty() {
                let bytes = self
                    .gatt
                    .next_notification(AIROHA_BLE_NOTIFY_UUID, timeout)
                    .await?;
                if bytes.is_empty() {
                    return Ok(0);
                }
                self.rx_queue.extend(bytes);
            }
            let n = buf.len().min(self.rx_queue.len());
            for slot in &mut buf[..n] {
                if let Some(byte) = self.rx_queue.pop_front() {
                    *slot = byte;
                }
            }
            Ok(n)
        })
    }

    fn write_all<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), TransportError>> {
        Box::pin(async move {
            for chunk in data.chunks(BLE_WRITE_CHUNK_MAX) {
                self.gatt
                    .write_char(AIROHA_BLE_WRITE_UUID, chunk, BleWriteMode::WithoutResponse)
                    .await?;
            }
            Ok(())
        })
    }

    fn flush(&mut self) -> BoxFuture<'_, Result<(), TransportError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Callback opening a BLE GATT transport when RFCOMM is unavailable or fails with errno 52/93.
pub type BleGattOpener<'a> =
    dyn FnMut() -> BoxFuture<'a, Result<Box<dyn BleGattTransport>, TransportError>> + Send + 'a;

/// Connect to a Technics `EAH-AZ100` using RFCOMM channel 21 with retry delays `0/350/700 ms`
/// via [`Clock::sleep`], failing fast to BLE GATT on errno `52`/`93` when GATT characteristics
/// are available.
///
/// # Errors
///
/// Returns [`TechnicsError::Transport`] or [`TechnicsError::Timeout`] if every available transport fails.
pub async fn connect_technics_stream(
    address: &str,
    rfcomm: &dyn RfcommConnector,
    clock: &dyn Clock,
    try_rfcomm: bool,
    has_ble_gatt: bool,
    open_ble: &mut BleGattOpener<'_>,
) -> Result<Box<dyn ByteStream>, TechnicsError> {
    let mut last_err: Option<TechnicsError> = None;

    if try_rfcomm {
        for delay_ms in RFCOMM_RETRY_DELAYS_MS {
            if delay_ms > 0 {
                clock.sleep(Duration::from_millis(delay_ms)).await;
            }
            match rfcomm.connect(address, TECHNICS_RFCOMM_CHANNEL).await {
                Ok(stream) => return Ok(stream),
                Err(err) => {
                    let early_fallback = has_ble_gatt && is_early_ble_fallback_error(&err);
                    let is_timeout = matches!(err, TransportError::Timeout(_));
                    last_err = Some(TechnicsError::from(err));
                    if early_fallback || is_timeout {
                        break;
                    }
                }
            }
        }
    }

    if has_ble_gatt {
        match open_ble().await {
            Ok(gatt) => {
                let ble_stream = BleGattByteStream::connect(BoxedBleGatt(gatt))
                    .await
                    .map_err(TechnicsError::from)?;
                return Ok(Box::new(ble_stream));
            }
            Err(err) => {
                last_err = Some(TechnicsError::from(err));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        TechnicsError::Transport("technics transport connect failed".to_owned())
    }))
}

struct BoxedBleGatt(Box<dyn BleGattTransport>);

impl BleGattTransport for BoxedBleGatt {
    fn subscribe<'a>(
        &'a mut self,
        char_uuid: &'a str,
    ) -> BoxFuture<'a, Result<(), TransportError>> {
        self.0.subscribe(char_uuid)
    }

    fn read_char<'a>(
        &'a mut self,
        char_uuid: &'a str,
    ) -> BoxFuture<'a, Result<Vec<u8>, TransportError>> {
        self.0.read_char(char_uuid)
    }

    fn write_char<'a>(
        &'a mut self,
        char_uuid: &'a str,
        data: &'a [u8],
        mode: BleWriteMode,
    ) -> BoxFuture<'a, Result<(), TransportError>> {
        self.0.write_char(char_uuid, data, mode)
    }

    fn next_notification<'a>(
        &'a mut self,
        char_uuid: &'a str,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<Vec<u8>, TransportError>> {
        self.0.next_notification(char_uuid, timeout)
    }
}

/// Active Airoha/Panasonic RACE protocol session over any [`ByteStream`].
pub struct RaceSession<S> {
    stream: S,
    clock: Arc<dyn Clock>,
    rx_buf: Vec<u8>,
    closed: bool,
}

impl<S: ByteStream> RaceSession<S> {
    /// Construct a new [`RaceSession`] backed by `stream` and `clock`.
    #[must_use]
    pub fn new(stream: S, clock: Arc<dyn Clock>) -> Self {
        Self {
            stream,
            clock,
            rx_buf: Vec::with_capacity(512),
            closed: false,
        }
    }

    /// Returns `true` after the underlying stream hit an unrecoverable I/O or timeout error.
    #[must_use]
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Borrow the session's monotonic [`Clock`].
    #[must_use]
    pub fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    /// Consume the session and return the underlying stream.
    #[must_use]
    pub fn into_inner(self) -> S {
        self.stream
    }

    async fn send_cmd(&mut self, race_id: u16, payload: &[u8]) -> Result<(), TechnicsError> {
        let frame = encode_race(RACE_TYPE_CMD_EXPECT_RESP, race_id, payload);
        if let Err(err) = self.stream.write_all(&frame).await {
            self.closed = true;
            return Err(match err {
                TransportError::Timeout(_) => {
                    TechnicsError::Timeout("technics rfcomm write timed out")
                }
                other => TechnicsError::Transport(format!("rfcomm write failed: {other}")),
            });
        }
        if let Err(err) = self.stream.flush().await {
            self.closed = true;
            return Err(TechnicsError::Transport(format!(
                "rfcomm flush failed: {err}"
            )));
        }
        Ok(())
    }

    async fn read_chunk_before(
        &mut self,
        deadline: std::time::Instant,
        timeout_msg: &'static str,
    ) -> Result<(), TechnicsError> {
        let mut tmp = [0u8; 1024];
        let now = self.clock.now();
        let Some(remaining) = deadline.checked_duration_since(now) else {
            self.closed = true;
            return Err(TechnicsError::Timeout(timeout_msg));
        };
        if remaining.is_zero() {
            self.closed = true;
            return Err(TechnicsError::Timeout(timeout_msg));
        }
        match self.stream.read_timeout(&mut tmp, remaining).await {
            Ok(0) => {
                self.closed = true;
                Err(TechnicsError::Transport(
                    "technics rfcomm connection closed".to_owned(),
                ))
            }
            Ok(n) => {
                self.rx_buf.extend_from_slice(&tmp[..n]);
                Ok(())
            }
            Err(TransportError::Timeout(_)) => {
                self.closed = true;
                Err(TechnicsError::Timeout(timeout_msg))
            }
            Err(err) => {
                self.closed = true;
                Err(TechnicsError::Transport(format!(
                    "rfcomm read failed: {err}"
                )))
            }
        }
    }

    async fn read_matching(
        &mut self,
        expected_type: u8,
        expected_id: u16,
        deadline: std::time::Instant,
    ) -> Result<Vec<u8>, TechnicsError> {
        loop {
            while let Some(frame) = take_race_frame(&mut self.rx_buf) {
                if frame.pkt_type == expected_type && frame.race_id == expected_id {
                    return Ok(frame.payload);
                }
            }
            self.read_chunk_before(deadline, "technics rfcomm response timed out")
                .await?;
        }
    }

    /// Send a RACE command (`0x5A`) and await its `0x5B` response payload.
    ///
    /// # Errors
    ///
    /// Returns [`TechnicsError`] on transport I/O failure or timeout.
    pub async fn exchange_response(
        &mut self,
        race_id: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>, TechnicsError> {
        self.send_cmd(race_id, payload).await?;
        let deadline = self.clock.now() + IO_TIMEOUT;
        self.read_matching(RACE_TYPE_RESP, race_id, deadline).await
    }

    /// Send a RACE command whose result arrives in a `0x5D` indication after a `0x5B` ack.
    ///
    /// # Errors
    ///
    /// Returns [`TechnicsError`] on transport I/O failure, non-zero ack status, or timeout.
    pub async fn exchange_indication(
        &mut self,
        race_id: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>, TechnicsError> {
        self.send_cmd(race_id, payload).await?;
        let deadline = self.clock.now() + IO_TIMEOUT;
        let ack = self
            .read_matching(RACE_TYPE_RESP, race_id, deadline)
            .await?;
        if ack.first().copied() != Some(0) {
            return Err(TechnicsError::Protocol(format!(
                "race 0x{race_id:04x} ack failed: {ack:02x?}"
            )));
        }
        self.read_matching(RACE_TYPE_IND, race_id, deadline).await
    }

    /// Send a `0x0D01` AWS relay command and wait directly for its `0x5D` indication whose
    /// embedded inner RACE frame matches `expected_inner_id`.
    ///
    /// Tolerates `0x5D` arriving before or without a `0x5B` ack while still failing fast
    /// if a `0x5B` response reports a non-zero error byte.
    ///
    /// # Errors
    ///
    /// Returns [`TechnicsError`] on transport/timeout failure, non-zero relay ack, or invalid inner frame.
    pub async fn exchange_relay(
        &mut self,
        relay_id: u16,
        payload: &[u8],
        expected_inner_id: u16,
    ) -> Result<RaceFrame, TechnicsError> {
        self.send_cmd(relay_id, payload).await?;
        let deadline = self.clock.now() + IO_TIMEOUT;
        loop {
            while let Some(frame) = take_race_frame(&mut self.rx_buf) {
                if frame.race_id != relay_id {
                    continue;
                }
                if frame.pkt_type == RACE_TYPE_RESP {
                    if let Some(&status) = frame.payload.first()
                        && status != 0
                    {
                        return Err(TechnicsError::Protocol(format!(
                            "race relay 0x{relay_id:04x} rejected with status 0x{status:02x}"
                        )));
                    }
                    continue;
                }
                if frame.pkt_type == RACE_TYPE_IND && frame.payload.len() >= 8 {
                    let mut inner_buf = frame.payload[2..].to_vec();
                    if let Some(inner) = take_race_frame(&mut inner_buf)
                        && inner.race_id == expected_inner_id
                    {
                        return Ok(inner);
                    }
                }
            }
            self.read_chunk_before(deadline, "technics rfcomm relay timed out")
                .await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use open_audioctl_transport::mock::MockBleGattTransport;

    use super::*;

    struct RecordingClock {
        base: std::time::Instant,
        sleeps: Mutex<Vec<Duration>>,
    }

    impl RecordingClock {
        fn new() -> Self {
            Self {
                base: std::time::Instant::now(),
                sleeps: Mutex::new(Vec::new()),
            }
        }

        fn sleeps(&self) -> Vec<Duration> {
            self.sleeps.lock().expect("sleeps").clone()
        }
    }

    impl Clock for RecordingClock {
        fn now(&self) -> std::time::Instant {
            let total: Duration = self.sleeps.lock().expect("sleeps").iter().copied().sum();
            self.base + total
        }

        fn sleep(&self, duration: Duration) -> BoxFuture<'_, ()> {
            self.sleeps.lock().expect("sleeps").push(duration);
            Box::pin(async {})
        }
    }

    struct ScriptedRfcomm {
        outcomes: Mutex<VecDeque<Result<(), TransportError>>>,
        calls: Mutex<Vec<(String, u8)>>,
    }

    impl RfcommConnector for ScriptedRfcomm {
        fn resolve_channel<'a>(
            &'a self,
            _address: &'a str,
            _service_uuid: &'a str,
        ) -> BoxFuture<'a, Result<u8, TransportError>> {
            Box::pin(async { Ok(TECHNICS_RFCOMM_CHANNEL) })
        }

        fn connect<'a>(
            &'a self,
            address: &'a str,
            channel: u8,
        ) -> BoxFuture<'a, Result<Box<dyn ByteStream>, TransportError>> {
            let addr = address.to_owned();
            Box::pin(async move {
                self.calls.lock().expect("lock calls").push((addr, channel));
                let next = self
                    .outcomes
                    .lock()
                    .expect("lock outcomes")
                    .pop_front()
                    .unwrap_or_else(|| Err(TransportError::Io("no scripted outcome".to_owned())));
                match next {
                    Ok(()) => Ok(
                        Box::new(open_audioctl_transport::mock::MockByteStream::default())
                            as Box<dyn ByteStream>,
                    ),
                    Err(err) => Err(err),
                }
            })
        }
    }

    #[tokio::test]
    async fn rfcomm_retries_with_0_350_700_ms_and_falls_back_early_on_errno_52_and_93() {
        // Case 1: transient IO errors retry all three delays [0, 350, 700] before succeeding.
        let clock = RecordingClock::new();
        let rfcomm = ScriptedRfcomm {
            outcomes: Mutex::new(VecDeque::from([
                Err(TransportError::Io(
                    "rfcomm connect: Device or resource busy (os error 16)".to_owned(),
                )),
                Err(TransportError::Io(
                    "rfcomm connect: Device or resource busy (os error 16)".to_owned(),
                )),
                Ok(()),
            ])),
            calls: Mutex::new(Vec::new()),
        };
        let mut opener = || -> BoxFuture<'_, Result<Box<dyn BleGattTransport>, TransportError>> {
            panic!("BLE fallback should not be invoked when RFCOMM succeeds")
        };
        let _stream = connect_technics_stream(
            "AA:BB:CC:DD:EE:FF",
            &rfcomm,
            &clock,
            true,
            true,
            &mut opener,
        )
        .await
        .expect("rfcomm succeeds on 3rd attempt");
        assert_eq!(rfcomm.calls.lock().expect("calls").len(), 3);
        assert_eq!(
            clock.sleeps(),
            vec![Duration::from_millis(350), Duration::from_millis(700)]
        );

        // Case 2: errno 52 or 93 with BLE GATT available aborts RFCOMM retries immediately and uses BLE.
        for errno in [52u32, 93u32] {
            let clock = RecordingClock::new();
            let rfcomm = ScriptedRfcomm {
                outcomes: Mutex::new(VecDeque::from([Err(TransportError::Io(format!(
                    "rfcomm connect: failure (os error {errno})"
                )))])),
                calls: Mutex::new(Vec::new()),
            };
            let mut ble_opened = false;
            let mut opener =
                || -> BoxFuture<'_, Result<Box<dyn BleGattTransport>, TransportError>> {
                    ble_opened = true;
                    let mock = MockBleGattTransport::default();
                    Box::pin(async move { Ok(Box::new(mock) as Box<dyn BleGattTransport>) })
                };
            let _stream = connect_technics_stream(
                "AA:BB:CC:DD:EE:FF",
                &rfcomm,
                &clock,
                true,
                true,
                &mut opener,
            )
            .await
            .expect("falls back to BLE GATT immediately");
            assert_eq!(rfcomm.calls.lock().expect("calls").len(), 1);
            assert!(
                clock.sleeps().is_empty(),
                "must not sleep after errno {errno}"
            );
            assert!(ble_opened);
        }
    }

    #[tokio::test]
    async fn ble_gatt_stream_subscribes_before_write_and_chunks_packets() {
        let mut mock = MockBleGattTransport::default();
        mock.push_notification(vec![0x05, 0x5B, 0x03, 0x00, 0x02, 0x00, 0x00]);
        let mut stream = BleGattByteStream::connect(mock).await.expect("connect");
        let payload = vec![0xAB; 300];
        stream.write_all(&payload).await.expect("write");

        let mut buf = [0u8; 4];
        assert_eq!(stream.read(&mut buf).await.expect("read 1"), 4);
        assert_eq!(buf, [0x05, 0x5B, 0x03, 0x00]);
        let mut rest = [0u8; 8];
        assert_eq!(stream.read(&mut rest).await.expect("read 2"), 3);
        assert_eq!(&rest[..3], &[0x02, 0x00, 0x00]);

        let inner = stream.into_inner();
        assert_eq!(inner.subscribed(), &[AIROHA_BLE_NOTIFY_UUID]);
        assert_eq!(inner.writes().len(), 2);
        assert_eq!(inner.writes()[0].1.len(), 240);
        assert_eq!(inner.writes()[1].1.len(), 60);
        assert_eq!(inner.writes()[0].2, BleWriteMode::WithoutResponse);
    }
}
