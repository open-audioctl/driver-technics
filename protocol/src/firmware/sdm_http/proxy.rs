//! Direct TCP, HTTP(S) CONNECT and SOCKS5 tunnels for Panasonic SDM.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use open_audioctl_transport::proxy::parse_proxy_url;
use openssl::base64::encode_block;
use openssl::ssl::{SslConnector, SslMethod, SslStream};

use crate::firmware::FirmwareError;

// Prepare credentials and the proxy trust store once across Digest and Range requests.
// Neither the original URL nor the wire credentials belong in diagnostic output.
pub(super) struct ProxySpec {
    host: String,
    port: u16,
    protocol: Protocol,
}

enum Protocol {
    Http {
        tls: Option<SslConnector>,
        basic: Option<String>,
    },
    Socks5 {
        auth: Option<Vec<u8>>,
    },
}

fn invalid_credentials() -> FirmwareError {
    FirmwareError::InvalidArgs("invalid SDM proxy credentials".to_owned())
}

// Both protocols use the RFC 1929 bound, measured in decoded octets.
fn decode_field(raw: &str, output: &mut Vec<u8>) -> Result<u8, FirmwareError> {
    let start = output.len();
    let mut bytes = raw.bytes();
    while let Some(byte) = bytes.next() {
        let decoded = if byte == b'%' {
            let mut digit = || {
                bytes
                    .next()
                    .and_then(|b| char::from(b).to_digit(16))
                    .ok_or_else(invalid_credentials)
            };
            u8::try_from(digit()? * 16 + digit()?).map_err(|_| invalid_credentials())?
        } else {
            byte
        };
        output.push(decoded);
    }
    let field = std::str::from_utf8(&output[start..]).map_err(|_| invalid_credentials())?;
    if field.is_empty() || field.chars().any(char::is_control) {
        return Err(invalid_credentials());
    }
    u8::try_from(field.len()).map_err(|_| invalid_credentials())
}

fn credentials(userinfo: &str) -> Result<(&str, &str), FirmwareError> {
    let (user, pass) = userinfo.split_once(':').ok_or_else(invalid_credentials)?;
    let max_encoded = 3 * usize::from(u8::MAX);
    if user.len() > max_encoded || pass.len() > max_encoded || userinfo.contains('@') {
        return Err(invalid_credentials());
    }
    Ok((user, pass))
}

fn socks_auth((user, pass): (&str, &str)) -> Result<Vec<u8>, FirmwareError> {
    let mut frame = Vec::with_capacity(user.len() + pass.len() + 3);
    frame.extend_from_slice(&[1, 0]);
    let len = decode_field(user, &mut frame)?;
    frame[1] = len;
    let pass_len = frame.len();
    frame.push(0);
    let len = decode_field(pass, &mut frame)?;
    frame[pass_len] = len;
    Ok(frame)
}

fn basic_auth((user, pass): (&str, &str)) -> Result<String, FirmwareError> {
    let mut frame = Vec::with_capacity(user.len() + pass.len() + 1);
    decode_field(user, &mut frame)?;
    if frame.contains(&b':') {
        return Err(invalid_credentials());
    }
    frame.push(b':');
    decode_field(pass, &mut frame)?;
    Ok(encode_block(&frame))
}

pub(super) fn parse_proxy_spec(raw: &str) -> Result<ProxySpec, FirmwareError> {
    let invalid = || FirmwareError::InvalidArgs("invalid or unsupported SDM proxy URL".to_owned());
    let legacy = !raw.contains("://");
    let normalized;
    let url = if legacy {
        if raw.chars().any(char::is_control) {
            return Err(invalid());
        }
        normalized = format!("http://{}", raw.trim());
        &normalized
    } else {
        raw
    };
    let parsed = parse_proxy_url(url).map_err(|_| invalid())?;
    if legacy && parsed.port.is_none() {
        return Err(invalid());
    }
    let authority = parsed.raw[parsed.scheme.len() + 3..]
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let socks = parsed.scheme.eq_ignore_ascii_case("socks5")
        || parsed.scheme.eq_ignore_ascii_case("socks5h");
    let pair = authority
        .rsplit_once('@')
        .map(|(pair, _)| credentials(pair))
        .transpose()?;
    let (protocol, default_port) = if socks {
        let auth = pair.map(socks_auth).transpose()?;
        (Protocol::Socks5 { auth }, 1080)
    } else {
        let basic = pair.map(basic_auth).transpose()?;
        let https = parsed.scheme.eq_ignore_ascii_case("https");
        let tls = if https {
            // Default system roots, SNI and hostname checks are independent of SDM's pinned CA.
            Some(
                SslConnector::builder(SslMethod::tls_client())
                    .map_err(|_| FirmwareError::Network("HTTPS proxy TLS setup failed".to_owned()))?
                    .build(),
            )
        } else {
            None
        };
        (Protocol::Http { tls, basic }, if https { 443 } else { 80 })
    };
    Ok(ProxySpec {
        host: parsed.host.to_owned(),
        port: parsed.port.unwrap_or(default_port),
        protocol,
    })
}

fn socks5_handshake(
    tcp: &mut TcpStream,
    host: &str,
    port: u16,
    auth: Option<&[u8]>,
) -> Result<(), FirmwareError> {
    // Offer exactly one method. A proxy cannot silently downgrade an authenticated connection.
    let method = if auth.is_some() { 2 } else { 0 };
    let mut reply = [0; 2];
    tcp.write_all(&[5, 1, method])
        .and_then(|()| tcp.read_exact(&mut reply))
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 method negotiation: {e}")))?;
    if reply != [5, method] {
        return Err(FirmwareError::Network(
            "SOCKS5 authentication method rejected".to_owned(),
        ));
    }
    if let Some(frame) = auth {
        tcp.write_all(frame)
            .and_then(|()| tcp.read_exact(&mut reply))
            .map_err(|e| FirmwareError::Network(format!("SOCKS5 authentication: {e}")))?;
        if reply != [1, 0] {
            return Err(FirmwareError::Network(
                "SOCKS5 authentication rejected".to_owned(),
            ));
        }
    }

    // Both supported SOCKS schemes have historically resolved SDM names at the proxy.
    let host_len = u8::try_from(host.len())
        .map_err(|_| FirmwareError::InvalidArgs("target host exceeds 255 bytes".to_owned()))?;
    let mut req = Vec::with_capacity(7 + host.len());
    req.extend_from_slice(&[5, 1, 0, 3, host_len]);
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    tcp.write_all(&req)
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 CONNECT write: {e}")))?;

    let mut hdr = [0; 4];
    tcp.read_exact(&mut hdr)
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 CONNECT reply read: {e}")))?;
    if hdr[..3] != [5, 0, 0] {
        return Err(FirmwareError::Network("SOCKS5 CONNECT rejected".to_owned()));
    }
    let tail_len = match hdr[3] {
        1 => 4 + 2,
        4 => 16 + 2,
        3 => {
            let mut len = [0];
            tcp.read_exact(&mut len)
                .map_err(|e| FirmwareError::Network(format!("SOCKS5 domain len read: {e}")))?;
            usize::from(len[0]) + 2
        }
        _ => {
            return Err(FirmwareError::Network(
                "SOCKS5 invalid address type".to_owned(),
            ));
        }
    };
    let mut discard = [0; 257];
    tcp.read_exact(&mut discard[..tail_len])
        .map_err(|e| FirmwareError::Network(format!("SOCKS5 reply tail read: {e}")))
}

fn http_connect_handshake(
    stream: &mut (impl Read + Write),
    host: &str,
    port: u16,
    basic: Option<&str>,
) -> Result<(), FirmwareError> {
    let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if let Some(basic) = basic {
        request.push_str("Proxy-Authorization: Basic ");
        request.push_str(basic);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|_| FirmwareError::Network("SDM proxy CONNECT write failed".to_owned()))?;

    // Stop exactly at the header boundary without consuming bytes from the tunnel.
    let mut resp = Vec::with_capacity(256);
    while !resp.ends_with(b"\r\n\r\n") {
        if resp.len() == 8192 {
            return Err(FirmwareError::Network(
                "SDM proxy CONNECT response headers too large".to_owned(),
            ));
        }
        let mut byte = [0];
        stream
            .read_exact(&mut byte)
            .map_err(|_| FirmwareError::Network("SDM proxy CONNECT read failed".to_owned()))?;
        resp.push(byte[0]);
    }
    let mut fields = resp.split(|b| *b == b' ' || *b == b'\r');
    if !matches!(fields.next(), Some(b"HTTP/1.0" | b"HTTP/1.1")) || fields.next() != Some(b"200") {
        return Err(FirmwareError::Network(
            "SDM proxy CONNECT rejected".to_owned(),
        ));
    }
    Ok(())
}

enum Tunnel {
    Tcp(TcpStream),
    Tls(SslStream<TcpStream>),
}

impl Read for Tunnel {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for Tunnel {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

pub(super) fn connect_sdm_tcp(
    host: &str,
    port: u16,
    proxy: Option<&ProxySpec>,
) -> Result<impl Read + Write, FirmwareError> {
    let address = proxy.map_or((host, port), |p| (p.host.as_str(), p.port));
    let mut tcp = TcpStream::connect(address)
        .map_err(|e| FirmwareError::Network(format!("SDM TCP connect: {e}")))?;
    let read_timeout = if proxy.is_some() { 20 } else { 15 };
    tcp.set_read_timeout(Some(Duration::from_secs(read_timeout)))
        .and_then(|()| tcp.set_write_timeout(Some(Duration::from_secs(15))))
        .map_err(|e| FirmwareError::Network(format!("SDM TCP timeout setup: {e}")))?;
    let Some(proxy) = proxy else {
        return Ok(Tunnel::Tcp(tcp));
    };
    match &proxy.protocol {
        Protocol::Http { tls, basic } => {
            let mut tunnel = if let Some(connector) = tls {
                let stream = connector.connect(&proxy.host, tcp).map_err(|_| {
                    FirmwareError::Verification("HTTPS proxy TLS handshake failed".to_owned())
                })?;
                Tunnel::Tls(stream)
            } else {
                Tunnel::Tcp(tcp)
            };
            http_connect_handshake(&mut tunnel, host, port, basic.as_deref())?;
            Ok(tunnel)
        }
        Protocol::Socks5 { auth } => {
            socks5_handshake(&mut tcp, host, port, auth.as_deref())?;
            Ok(Tunnel::Tcp(tcp))
        }
    }
}

#[cfg(test)]
mod tests;
