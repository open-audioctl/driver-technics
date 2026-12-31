use std::net::TcpListener;
use std::thread;

use super::*;
use crate::firmware::sdm_http::{RawHttpOutcome, SdmEndpoint, build_digest_header, sdm_raw_get};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::PKey;
use openssl::ssl::{NameType, SslAcceptor, SslMethod};
use openssl::x509::extension::SubjectAlternativeName;
use openssl::x509::{X509, X509NameBuilder};

const TARGET: &str = "sdm.invalid";
const BASIC: &str = concat!("Proxy-Authorization: Basic ", "dXNlcjpwYXNz", "\r\n");
const CONNECT: &str = "CONNECT sdm.invalid:443 HTTP/1.1\r\nHost: sdm.invalid:443\r\n";
const OK: &[u8] = b"HTTP/1.1 200 Connection established\r\n\r\n";

fn serve(listener: &TcpListener) -> TcpStream {
    let (tcp, _) = listener.accept().expect("loopback connection");
    let timeout = Some(Duration::from_secs(3));
    tcp.set_read_timeout(timeout).expect("read timeout");
    tcp.set_write_timeout(timeout).expect("write timeout");
    tcp
}

fn through_proxy(prefix: &str, server: impl FnOnce(TcpStream) + Send) -> Result<(), FirmwareError> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("loopback listener");
    let address = listener.local_addr().expect("bound address");
    let proxy = parse_proxy_spec(&format!("{prefix}{address}/ignored"))?;
    thread::scope(|scope| {
        scope.spawn(move || server(serve(&listener)));
        connect_sdm_tcp(TARGET, 443, Some(&proxy)).map(drop)
    })
}

fn read_headers(stream: &mut impl Read) -> String {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).expect("HTTP headers");
        bytes.push(byte[0]);
        assert!(bytes.len() <= 8192);
    }
    String::from_utf8(bytes).expect("HTTP text")
}

#[test]
fn http_connect_sends_preemptive_basic_only_for_explicit_credentials() {
    for (prefix, auth) in [("", ""), (concat!("http://", "u%73er:p%61ss@"), BASIC)] {
        through_proxy(prefix, |mut tcp| {
            let request = read_headers(&mut tcp);
            tcp.write_all(OK).expect("CONNECT response");
            assert_eq!(request, format!("{CONNECT}{auth}\r\n"));
        })
        .expect("HTTP tunnel");
    }
}

#[test]
fn connect_errors_hide_untrusted_status_text_and_reject_malformed_responses() {
    for response in [
        "HTTP/1.1 407 echoed-userinfo\r\n\r\n".to_owned(),
        "echoed-userinfo 200 OK\r\n\r\n".to_owned(),
        format!("HTTP/1.1 200 OK\r\nX: {}\r\n\r\n", "x".repeat(8192)),
    ] {
        let err = through_proxy("http://", |mut tcp| {
            read_headers(&mut tcp);
            tcp.write_all(response.as_bytes()).expect("bad response");
        })
        .expect_err("rejected CONNECT");
        assert!(!format!("{err:?}").contains("echoed-userinfo"));
    }
}

fn local_tls(name: &str) -> (SslAcceptor, X509) {
    let curve = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&curve).unwrap()).unwrap();
    let mut subject = X509NameBuilder::new().unwrap();
    subject.append_entry_by_nid(Nid::COMMONNAME, name).unwrap();
    let subject = subject.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap())
        .unwrap();
    cert.set_subject_name(&subject).unwrap();
    cert.set_issuer_name(&subject).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    let mut names = SubjectAlternativeName::new();
    if name.parse::<std::net::IpAddr>().is_ok() {
        names.ip(name);
    } else {
        names.dns(name);
    }
    let san = names.build(&cert.x509v3_context(None, None)).unwrap();
    cert.append_extension(san).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    let cert = cert.build();
    let mut server = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server()).unwrap();
    server.set_private_key(&key).unwrap();
    server.set_certificate(&cert).unwrap();
    (server.build(), cert)
}

#[test]
fn untrusted_https_proxy_fails_during_tls_before_connect() {
    let (proxy, _) = local_tls("127.0.0.1");
    let err = through_proxy(concat!("https://", "u:p@"), |tcp| {
        assert!(proxy.accept(tcp).is_err());
    });
    assert!(matches!(err, Err(FirmwareError::Verification(_))));
}

fn trust(cert: X509) -> SslConnector {
    let mut client = SslConnector::builder(SslMethod::tls_client()).unwrap();
    client.cert_store_mut().add_cert(cert).unwrap();
    client.build()
}

// Each test trusts only its own synthetic proxy in addition to the system roots.
// This keeps the process-wide OpenSSL trust environment untouched.
fn local_https_proxy(listener: &TcpListener, cert: X509) -> ProxySpec {
    let port = listener.local_addr().unwrap().port();
    let mut proxy = parse_proxy_spec(&format!("https://{}@localhost:{port}", "user:pass")).unwrap();
    let Protocol::Http {
        tls: Some(connector),
        ..
    } = &mut proxy.protocol
    else {
        panic!("expected HTTPS proxy");
    };
    *connector = trust(cert);
    proxy
}

#[test]
fn trusted_https_proxy_with_wrong_hostname_is_rejected() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let (server, cert) = local_tls("other.invalid");
    let proxy = local_https_proxy(&listener, cert);
    thread::scope(|scope| {
        scope.spawn(|| assert!(server.accept(serve(&listener)).is_err()));
        let result = connect_sdm_tcp(TARGET, 443, Some(&proxy));
        assert!(matches!(result, Err(FirmwareError::Verification(_))));
    });
}

#[test]
fn https_connect_separates_proxy_sni_and_basic_from_sdm_tls_cn_and_digest() {
    for inner_name in [TARGET, "other.invalid"] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let (outer, proxy_cert) = local_tls("localhost");
        let (inner, sdm_cert) = local_tls(inner_name);
        let endpoint = SdmEndpoint {
            host: TARGET,
            port: 443,
            path: "/check",
            user_agent: "test",
            x_id: "fixture",
            proxy: Some(local_https_proxy(&listener, proxy_cert)),
        };
        let digest = build_digest_header("unit", "test", "sdm", "nonce", "GET", "/check").unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut stream = outer.accept(serve(&listener)).expect("proxy TLS");
                assert_eq!(
                    stream.ssl().servername(NameType::HOST_NAME),
                    Some("localhost")
                );
                assert_eq!(read_headers(&mut stream), format!("{CONNECT}{BASIC}\r\n"));
                stream.write_all(OK).unwrap();
                let mut stream = inner.accept(stream).expect("SDM TLS");
                assert_eq!(stream.ssl().servername(NameType::HOST_NAME), Some(TARGET));
                if inner_name == TARGET {
                    let request = read_headers(&mut stream);
                    assert!(request.starts_with("GET /check HTTP/1.1\r\n"));
                    assert!(request.contains("\r\nAuthorization: Digest "));
                    assert!(!request.contains("Proxy-Authorization"));
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                        .unwrap();
                } else {
                    assert!(!matches!(stream.read(&mut [0]), Ok(1)));
                }
            });
            let response = sdm_raw_get(
                &trust(sdm_cert),
                &endpoint,
                Some(&digest),
                None,
                2,
                Some(2),
                &std::sync::atomic::AtomicBool::new(false),
                &mut |_, _| {},
            );
            if inner_name == TARGET {
                assert!(matches!(response, Ok(RawHttpOutcome::Complete(r)) if r.body == b"ok"));
            } else {
                assert!(matches!(response, Err(FirmwareError::Verification(_))));
            }
        });
    }
}

fn expect_bytes(tcp: &mut TcpStream, bytes: &[u8]) {
    let mut actual = vec![0; bytes.len()];
    tcp.read_exact(&mut actual).expect("SOCKS frame");
    assert_eq!(actual, bytes);
}

#[test]
fn socks5_negotiates_one_method_and_resolves_the_target_at_the_proxy() {
    for scheme in ["socks5", "socks5h"] {
        for (pair, method) in [("", 0), ("u%40:p%3a+%25@", 2)] {
            through_proxy(&format!("{scheme}://{pair}"), |mut tcp| {
                expect_bytes(&mut tcp, &[5, 1, method]);
                tcp.write_all(&[5, method]).expect("method selection");
                if method == 2 {
                    expect_bytes(&mut tcp, b"\x01\x02u@\x04p:+%");
                    tcp.write_all(&[1, 0]).expect("authentication reply");
                }
                expect_bytes(&mut tcp, b"\x05\x01\x00\x03\x0bsdm.invalid\x01\xbb");
                tcp.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])
                    .expect("connected");
            })
            .expect("SOCKS tunnel");
        }
    }
}

#[test]
fn socks5_rejects_downgrade_and_auth_failure_before_connect() {
    for (method, reply) in [(0, None), (255, None), (2, Some([1, 1])), (2, Some([2, 0]))] {
        let result = through_proxy(concat!("socks5h://", "u:p@"), |mut tcp| {
            expect_bytes(&mut tcp, &[5, 1, 2]);
            tcp.write_all(&[5, method]).expect("method reply");
            if let Some(reply) = reply {
                expect_bytes(&mut tcp, b"\x01\x01u\x01p");
                tcp.write_all(&reply).expect("auth reply");
            }
            assert_eq!(tcp.read(&mut [0]).expect("end of connection"), 0);
        });
        assert!(matches!(result, Err(FirmwareError::Network(_))));
    }
}

#[test]
fn parses_default_and_explicit_ports_including_legacy_and_ipv6() {
    for (url, port) in [
        ("http://127.0.0.1:10808/", 10808),
        ("192.0.2.10:8080", 8080),
        ("socks5://127.0.0.1:10808", 10808),
        ("socks5h://127.0.0.1:10808", 10808),
        ("http://proxy.test", 80),
        ("HTTPS://proxy.test", 443),
        ("socks5://proxy.test", 1080),
        ("socks5h://[::1]", 1080),
    ] {
        assert_eq!(parse_proxy_spec(url).expect("proxy").port, port);
    }
    assert!(parse_proxy_spec("ftp://127.0.0.1:21").is_err());
    assert!(parse_proxy_spec("proxy.test").is_err());
}

#[test]
fn invalid_userinfo_is_rejected_without_echoing_input() {
    for pair in [
        "",
        "u",
        "u:",
        ":p",
        "u:p%",
        "u:p%0",
        "u:p%GG",
        "%ff:p",
        "u:%00",
        "u:%0D%0A",
        "u%3A:p",
        "u:p@extra",
        &format!("u:{}", "%41".repeat(256)),
        &format!("{}:p", "u".repeat(256)),
    ] {
        let url = format!("http://{pair}@proxy.test/?token=echoed-query");
        let Err(FirmwareError::InvalidArgs(err)) = parse_proxy_spec(&url) else {
            panic!("expected malformed credentials to be rejected");
        };
        assert!(!err.contains("echoed-query"));
    }
}
