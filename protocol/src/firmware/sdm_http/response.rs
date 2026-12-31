//! Bounded HTTP/1.1 response header/body reader and chunked transfer decoder for Panasonic SDM.

use std::io::Read;
use std::sync::atomic::AtomicBool;

use super::{RawHttpOutcome, RawHttpResponse, check_cancelled};
use crate::firmware::FirmwareError;

const CHUNKED_FRAMING_OVERHEAD_BYTES: usize = 64 * 1024;

#[expect(
    clippy::too_many_lines,
    reason = "parses HTTP response headers, enforces size caps and expected XML size, and reads bounded body"
)]
pub(super) fn read_http_response<R: Read, F: FnMut(u64, Option<u64>)>(
    reader: &mut R,
    max_bytes: usize,
    expected_size: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<RawHttpOutcome, FirmwareError> {
    let mut raw = Vec::with_capacity(4096);
    let mut header_end = None;
    let mut buf = [0u8; 8192];

    while header_end.is_none() {
        check_cancelled(cancel)?;
        let n = reader
            .read(&mut buf)
            .map_err(|e| FirmwareError::Network(format!("HTTPS header read: {e}")))?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = find_header_end(&raw) {
            header_end = Some(pos);
        }
        if raw.len() > 64 * 1024 && header_end.is_none() {
            return Err(FirmwareError::Network("HTTP headers too large".to_owned()));
        }
    }

    let hdr_end = header_end
        .ok_or_else(|| FirmwareError::Network("incomplete HTTP response headers".to_owned()))?;
    let hdr_text = String::from_utf8_lossy(&raw[..hdr_end]);
    let mut lines = hdr_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| FirmwareError::Network("missing HTTP status line".to_owned()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| FirmwareError::Network(format!("invalid HTTP status: {status_line}")))?;

    let mut content_length: Option<u64> = None;
    let mut chunked = false;
    let mut www_authenticate = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "content-length" => content_length = val.parse::<u64>().ok(),
                "transfer-encoding" if val.to_ascii_lowercase().contains("chunked") => {
                    chunked = true;
                }
                "www-authenticate" => www_authenticate = Some(val.to_owned()),
                _ => {}
            }
        }
    }

    let max_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if let Some(cl) = content_length {
        if cl > max_u64 {
            return Err(FirmwareError::Verification(format!(
                "SDM Content-Length ({cl} B) exceeds maximum allowed size ({max_bytes} B)"
            )));
        }
        if status == 200
            && let Some(expected) = expected_size
            && cl != expected
        {
            return Err(FirmwareError::Verification(format!(
                "SDM Content-Length ({cl} B) does not match expected XML size ({expected} B)"
            )));
        }
    }

    let raw_cap = if chunked {
        max_bytes
            .saturating_add(max_bytes / 8)
            .saturating_add(CHUNKED_FRAMING_OVERHEAD_BYTES)
    } else {
        max_bytes
    };
    let mut body = raw[hdr_end + 4..].to_vec();
    if !chunked
        && let Some(expected) = content_length
        && let Ok(expected_usize) = usize::try_from(expected)
        && body.len() > expected_usize
    {
        body.truncate(expected_usize);
    }
    if body.len() > raw_cap {
        return Err(FirmwareError::Verification(format!(
            "SDM response body exceeds maximum allowed size ({max_bytes} B)"
        )));
    }
    on_progress(body.len() as u64, content_length);

    loop {
        if !chunked
            && let Some(expected) = content_length
            && (body.len() as u64) >= expected
        {
            break;
        }
        check_cancelled(cancel)?;
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let take = if !chunked
                    && let Some(expected) = content_length
                    && let Ok(expected_usize) = usize::try_from(expected)
                {
                    n.min(expected_usize.saturating_sub(body.len()))
                } else {
                    n
                };
                if body.len().saturating_add(take) > raw_cap {
                    return Err(FirmwareError::Verification(format!(
                        "SDM response body exceeds maximum allowed size ({max_bytes} B)"
                    )));
                }
                body.extend_from_slice(&buf[..take]);
                on_progress(body.len() as u64, content_length);
            }
            Err(e) => {
                return Ok(RawHttpOutcome::Interrupted {
                    status,
                    content_length,
                    partial_body: body,
                    err: FirmwareError::Network(format!("HTTPS body read: {e}")),
                });
            }
        }
    }

    if chunked {
        body = decode_chunked(&body, max_bytes)?;
    } else if let Some(expected) = content_length
        && let Ok(expected_usize) = usize::try_from(expected)
        && body.len() > expected_usize
    {
        body.truncate(expected_usize);
    }

    Ok(RawHttpOutcome::Complete(RawHttpResponse {
        status,
        content_length,
        www_authenticate,
        body,
    }))
}

pub(super) fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn decode_chunked(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, FirmwareError> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut saw_terminator = false;
    while pos < data.len() {
        let Some(crlf) = data[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Err(FirmwareError::Network(
                "truncated chunked size line (missing CRLF)".to_owned(),
            ));
        };
        let size_str = String::from_utf8_lossy(&data[pos..pos + crlf]);
        let size_hex = size_str.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| FirmwareError::Network(format!("invalid chunk size: {size_hex}")))?;
        pos += crlf + 2;
        if size == 0 {
            saw_terminator = true;
            break;
        }
        let Some(end) = pos.checked_add(size).filter(|&end| end <= data.len()) else {
            return Err(FirmwareError::Network("truncated chunked body".to_owned()));
        };
        if out.len().saturating_add(size) > max_bytes {
            return Err(FirmwareError::Verification(format!(
                "SDM chunked response exceeds maximum allowed size ({max_bytes} B)"
            )));
        }
        out.extend_from_slice(&data[pos..end]);
        pos = end;
        if data.get(pos..pos + 2) != Some(b"\r\n") {
            return Err(FirmwareError::Network(
                "truncated chunked body (missing chunk trailer CRLF)".to_owned(),
            ));
        }
        pos += 2;
    }
    if !saw_terminator {
        return Err(FirmwareError::Network(
            "truncated chunked body (missing terminating zero chunk)".to_owned(),
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::firmware::sdm_http::MAX_SDM_RESPONSE_BYTES;

    struct HeaderThenFailReader {
        headers: Vec<u8>,
        sent_headers: bool,
        body_reads: usize,
    }

    impl Read for HeaderThenFailReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if !self.sent_headers {
                self.sent_headers = true;
                let n = self.headers.len().min(buf.len());
                buf[..n].copy_from_slice(&self.headers[..n]);
                return Ok(n);
            }
            self.body_reads += 1;
            let fill = buf.len().min(1024);
            buf[..fill].fill(0xAA);
            Ok(fill)
        }
    }

    #[test]
    fn decodes_http_chunked_transfer_encoding_and_rejects_overflow_and_oversized() {
        let raw = b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(raw, 64).expect("chunked"), b"Wikipedia");

        // Overflowing chunk size (`usize::MAX` on 64-bit) must return Err cleanly without panic.
        let overflow = b"ffffffffffffffff\r\nabc\r\n";
        assert!(matches!(
            decode_chunked(overflow, MAX_SDM_RESPONSE_BYTES),
            Err(FirmwareError::Network(_))
        ));

        // Chunked payload larger than max_bytes must be rejected.
        assert!(matches!(
            decode_chunked(raw, 5),
            Err(FirmwareError::Verification(_))
        ));

        // Truncated chunk size line lacking CRLF must return Err instead of silent truncation.
        assert!(matches!(
            decode_chunked(b"4\r\nWiki\r\n5", 64),
            Err(FirmwareError::Network(_))
        ));
        // Missing CRLF after chunk payload or missing terminating zero chunk must fail.
        assert!(matches!(
            decode_chunked(b"4\r\nWiki", 64),
            Err(FirmwareError::Network(_))
        ));
        assert!(matches!(
            decode_chunked(b"4\r\nWiki\r\n", 64),
            Err(FirmwareError::Network(_))
        ));
    }

    #[test]
    fn read_http_response_enforces_max_cap_and_xml_size_before_body_download() {
        let cancel = AtomicBool::new(false);

        // Content-Length exceeding max_bytes must fail immediately before reading body.
        let mut oversized_cl = HeaderThenFailReader {
            headers: b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\n\r\n".to_vec(),
            sent_headers: false,
            body_reads: 0,
        };
        let err = read_http_response(&mut oversized_cl, 1024, None, &cancel, &mut |_, _| {})
            .err()
            .expect("oversized content-length must fail");
        assert!(matches!(err, FirmwareError::Verification(_)));
        assert_eq!(oversized_cl.body_reads, 0, "must reject before body reads");

        // Content-Length mismatching XML expected_size must fail immediately before reading body.
        let mut mismatch_cl = HeaderThenFailReader {
            headers: b"HTTP/1.1 200 OK\r\nContent-Length: 512\r\n\r\n".to_vec(),
            sent_headers: false,
            body_reads: 0,
        };
        let err = read_http_response(&mut mismatch_cl, 1024, Some(256), &cancel, &mut |_, _| {})
            .err()
            .expect("mismatched content-length must fail");
        assert!(matches!(err, FirmwareError::Verification(_)));
        assert_eq!(mismatch_cl.body_reads, 0, "must reject before body reads");

        // Unbounded EOF-delimited body exceeding max_bytes must stop cleanly at the cap.
        let mut unbounded = HeaderThenFailReader {
            headers: b"HTTP/1.1 200 OK\r\n\r\n".to_vec(),
            sent_headers: false,
            body_reads: 0,
        };
        let err = read_http_response(&mut unbounded, 256, None, &cancel, &mut |_, _| {})
            .err()
            .expect("unbounded body exceeding cap must fail");
        assert!(matches!(err, FirmwareError::Verification(_)));
        assert_eq!(unbounded.body_reads, 1);

        // Matching Content-Length within cap succeeds.
        let mut ok_stream =
            Cursor::new(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".as_slice());
        let outcome = read_http_response(&mut ok_stream, 64, Some(5), &cancel, &mut |_, _| {})
            .expect("valid response");
        let RawHttpOutcome::Complete(resp) = outcome else {
            panic!("expected complete response");
        };
        assert_eq!(resp.body, b"hello");
    }
}
