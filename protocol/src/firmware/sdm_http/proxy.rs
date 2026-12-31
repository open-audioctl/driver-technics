//! Outbound TCP dialing and HTTP `CONNECT` / `SOCKS5` proxy handshakes for Panasonic SDM.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use open_audioctl_transport::proxy::{parse_proxy_url, redact_proxy_url};

use super::response::find_header_end;
use crate::firmware::FirmwareError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProxyScheme {
    HttpConnect,
    Socks5,
}

fn parse_proxy_spec(raw: &str) -> Result<(ProxyScheme, String, u16), FirmwareError> {
    let trimmed = raw.trim();
    let safe = redact_proxy_url(trimmed);
    let normalized = if trimmed.contains("://") {
        std::borrow::Cow::Borrowed(trimmed)
    } else {
        std::borrow::Cow::Owned(format!("http://{trimmed}"))
    };
    let parsed = parse_proxy_url(&normalized).map_err(|_| {
        FirmwareError::InvalidArgs(format!(
            "invalid or unsupported SDM proxy URL (use http:// or socks5:// with :port): {safe}"
        ))
    })?;
    let scheme = if parsed.scheme.eq_ignore_ascii_case("http") {
        ProxyScheme::HttpConnect
    } else if parsed.scheme.eq_ignore_ascii_case("socks5")
        || parsed.scheme.eq_ignore_ascii_case("socks5h")
    {
        ProxyScheme::Socks5
    } else {
        return Err(FirmwareError::InvalidArgs(format!(
            "unsupported SDM proxy scheme (use http:// or socks5://): {safe}"
        )));
    };
    let port = parsed
        .port
        .ok_or_else(|| FirmwareError::InvalidArgs(format!("SDM proxy missing :port: {safe}")))?;
    Ok((scheme, parsed.host.to_owned(), port))
}

fn socks5_handshake(tcp: &mut TcpStream, host: &str, port: u16) -> Result<(), FirmwareError> {
    tcp.write_all(&[0x05, 0x01, 0x00])
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 greeting write: {e}")))?;
    let mut greet = [0u8; 2];
    tcp.read_exact(&mut greet)
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 greeting read: {e}")))?;
    if greet != [0x05, 0x00] {
        return Err(FirmwareError::Network(format!(
            "SOCKS5 proxy rejected no-auth greeting: {greet:02x?}"
        )));
    }

    let host_bytes = host.as_bytes();
    let host_len = u8::try_from(host_bytes.len())
        .map_err(|_| FirmwareError::InvalidArgs("target host exceeds 255 bytes".to_owned()))?;
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_len]);
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&port.to_be_bytes());
    tcp.write_all(&req)
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 CONNECT write: {e}")))?;
    tcp.flush()
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 CONNECT flush: {e}")))?;

    let mut hdr = [0u8; 4];
    tcp.read_exact(&mut hdr)
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 CONNECT reply read: {e}")))?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(FirmwareError::Network(format!(
            "SOCKS5 CONNECT {host}:{port} failed with code 0x{:02x}",
            hdr[1]
        )));
    }
    let tail_len = match hdr[3] {
        0x01 => 4 + 2,
        0x04 => 16 + 2,
        0x03 => {
            let mut l = [0u8; 1];
            tcp.read_exact(&mut l)
                .map_err(|e| FirmwareError::Network(format!("SOCKS5 domain len read: {e}")))?;
            usize::from(l[0]) + 2
        }
        other => {
            return Err(FirmwareError::Network(format!(
                "SOCKS5 unknown ATYP 0x{other:02x}"
            )));
        }
    };
    let mut discard = vec![0u8; tail_len];
    tcp.read_exact(&mut discard)
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 reply tail read: {e}")))?;
    Ok(())
}

fn http_connect_handshake(tcp: &mut TcpStream, host: &str, port: u16) -> Result<(), FirmwareError> {
    let connect_req = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
    tcp.write_all(connect_req.as_bytes())
        .map_err(|e| FirmwareError::Network(format!("SDM proxy CONNECT write: {e}")))?;
    tcp.flush()
        .map_err(|e| FirmwareError::Network(format!("SDM proxy CONNECT flush: {e}")))?;

    let mut resp = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while find_header_end(&resp).is_none() {
        let n = tcp
            .read(&mut byte)
            .map_err(|e| FirmwareError::Network(format!("SDM proxy CONNECT read: {e}")))?;
        if n == 0 {
            return Err(FirmwareError::Network(
                "SDM proxy closed connection during CONNECT".to_owned(),
            ));
        }
        resp.push(byte[0]);
        if resp.len() > 8192 {
            return Err(FirmwareError::Network(
                "SDM proxy CONNECT response headers too large".to_owned(),
            ));
        }
    }
    let first_line = String::from_utf8_lossy(&resp)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned();
    let status = first_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if status != 200 {
        return Err(FirmwareError::Network(format!(
            "SDM proxy CONNECT {host}:{port} rejected: {first_line}"
        )));
    }
    Ok(())
}

pub(super) fn connect_sdm_tcp(
    host: &str,
    port: u16,
    proxy: Option<&str>,
) -> Result<TcpStream, FirmwareError> {
    let Some(proxy_raw) = proxy.map(str::trim).filter(|s| !s.is_empty()) else {
        let tcp = TcpStream::connect((host, port))
            .map_err(|e| FirmwareError::Network(format!("TCP connect {host}:{port}: {e}")))?;
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(15)));
        return Ok(tcp);
    };

    let (scheme, p_host, p_port) = parse_proxy_spec(proxy_raw)?;
    let mut tcp = TcpStream::connect((p_host.as_str(), p_port)).map_err(|e| {
        FirmwareError::Network(format!("SDM proxy TCP connect {p_host}:{p_port}: {e}"))
    })?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(15)));

    match scheme {
        ProxyScheme::HttpConnect => http_connect_handshake(&mut tcp, host, port)?,
        ProxyScheme::Socks5 => socks5_handshake(&mut tcp, host, port)?,
    }
    Ok(tcp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_and_socks5_proxy_specs() {
        assert_eq!(
            parse_proxy_spec("http://127.0.0.1:10808/").expect("http"),
            (ProxyScheme::HttpConnect, "127.0.0.1".to_owned(), 10808)
        );
        assert_eq!(
            parse_proxy_spec("192.0.2.10:8080").expect("bare"),
            (ProxyScheme::HttpConnect, "192.0.2.10".to_owned(), 8080)
        );
        assert_eq!(
            parse_proxy_spec("socks5://127.0.0.1:10808").expect("socks5"),
            (ProxyScheme::Socks5, "127.0.0.1".to_owned(), 10808)
        );
        assert_eq!(
            parse_proxy_spec("socks5h://127.0.0.1:10808").expect("socks5h"),
            (ProxyScheme::Socks5, "127.0.0.1".to_owned(), 10808)
        );
        assert!(parse_proxy_spec("ftp://127.0.0.1:21").is_err());
        assert!(parse_proxy_spec("https://127.0.0.1:8443").is_err());
        assert!(parse_proxy_spec("http://127.0.0.1").is_err());
    }
}
