//! Patch 0004: what the `http3` feature leaves alone, and what HTTP/3 answers
//! say of their connection.
mod common;
use common::*;
use reqwest::tls::{TlsInfo, Version};
use std::io::{Read, Write};

/// Upstream's feature moves every client that doesn't choose a TLS backend to
/// rustls, and stops native-tls offering HTTP/2.
#[test]
fn default_clients_keep_native_tls_and_http2() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut hello = vec![0; 4096];
        let read = socket.read(&mut hello).unwrap();
        hello.truncate(read);
        socket.write_all(b"not TLS at all, sorry\r\n").unwrap();
        hello
    });
    let client = reqwest::blocking::Client::builder().no_proxy().build();
    let error = format!("{:?}", client.unwrap().get(url).send().unwrap_err());
    #[cfg(target_os = "linux")]
    assert!(error.contains("SSL routines"), "not OpenSSL's: {error}");
    let hello = server.join().unwrap();
    let offered = b"\x02h2\x08http/1.1";
    assert!(
        hello.windows(offered.len()).any(|w| w == offered),
        "{error}"
    );
}

#[test]
fn answers_say_their_connections_tls() {
    let s = server(Udp::Good);
    let (b, _) = builder(&[&s], &[&s], 2000);
    let c = b.no_proxy().tls_info(true).build().unwrap();
    let r = c.get(url(&s)).send().unwrap();
    assert_eq!(r.version(), http::Version::HTTP_3);
    let info = r.extensions().get::<TlsInfo>().unwrap();
    assert_eq!(info.peer_certificate(), Some(&s.cert[..]));
    assert_eq!(info.version(), Some(Version::TLS_1_3));
}
