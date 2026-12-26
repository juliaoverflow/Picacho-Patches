//! The servers, and the client asking them.
#![allow(dead_code, reason = "each file of tests uses some")]

use h3::error::Code;
use http::{HeaderMap, Version};
use reqwest::blocking::Client;
use reqwest::tls::{Http3Handshake, Http3Handshaking, Http3Tls};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// What a server does over HTTP/3. "First": to the first request only.
#[derive(Clone, PartialEq)]
pub enum Udp {
    Good,
    /// Nothing listens.
    None,
    /// A network that drops UDP.
    Silent,
    /// Answers the first request, then sends GOAWAY.
    GoAway,
    /// Closes the connection once it has the first request.
    DropFirst,
    RejectFirst,
    /// Answers after so many seconds.
    Slow(u64),
    /// Sends GOAWAY amid the first answer, and ends it two seconds later.
    Trickle,
    Redirect(String),
}

/// Answers one HTTP/1.1 request, offering HTTP/3.
async fn over_tcp(
    acceptor: tokio_rustls::TlsAcceptor,
    socket: tokio::net::TcpStream,
    asked: Arc<AtomicUsize>,
) {
    let Ok(mut stream) = acceptor.accept(socket).await else {
        return;
    };
    let (mut request, mut buffer) = (Vec::new(), [0; 4096]);
    loop {
        let read = stream.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            return;
        }
        request.extend(&buffer[..read]);
        // The tests' bodies say "payload".
        let text = String::from_utf8_lossy(&request);
        if text.contains("\r\n\r\n") && (!text.starts_with("POST") || text.contains("payload")) {
            break;
        }
    }
    asked.fetch_add(1, SeqCst);
    let answer = "HTTP/1.1 200 OK\r\nalt-svc: h3=\":443\"\r\n\
                  content-length: 3\r\nconnection: close\r\n\r\ntcp";
    let _ = stream.write_all(answer.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// A server on 127.0.0.1 (also `named.test`) with HTTP/1.1 over TCP, which
/// answers "tcp", and HTTP/3 over UDP on the same port, which answers "udp".
pub struct Server {
    pub port: u16,
    pub cert: rustls::pki_types::CertificateDer<'static>,
    /// Requests over TCP.
    pub tcp: Arc<AtomicUsize>,
    /// Requests over HTTP/3, its connections, and their bodies' bytes.
    pub udp: Arc<AtomicUsize>,
    pub conns: Arc<AtomicUsize>,
    pub bytes: Arc<AtomicUsize>,
    pub open: Arc<Mutex<Vec<quinn::Connection>>>,
    _hole: Option<std::net::UdpSocket>,
    _rt: tokio::runtime::Runtime,
}

pub fn server(kind: Udp) -> Server {
    let key =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "named.test".into()]).unwrap();
    let cert = key.cert.der().clone();
    let config = |alpn: &[u8]| {
        let mut t = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
            )
            .unwrap();
        t.alpn_protocols = vec![alpn.to_vec()];
        t
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    l.set_nonblocking(true).unwrap();
    let (tcp, udp, conns, open) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(vec![])),
    );
    let bytes = Arc::new(AtomicUsize::new(0));
    let acc = tokio_rustls::TlsAcceptor::from(Arc::new(config(b"http/1.1")));
    let n = tcp.clone();
    let l = tokio::net::TcpListener::from_std(l).unwrap();
    rt.spawn(async move {
        while let Ok((socket, _)) = l.accept().await {
            tokio::spawn(over_tcp(acc.clone(), socket, n.clone()));
        }
    });
    let hole =
        (kind == Udp::Silent).then(|| std::net::UdpSocket::bind(("127.0.0.1", port)).unwrap());
    if kind != Udp::None && kind != Udp::Silent {
        let ep = quinn::Endpoint::server(
            quinn::ServerConfig::with_crypto(Arc::new(
                quinn::crypto::rustls::QuicServerConfig::try_from(config(b"h3")).unwrap(),
            )),
            ([127, 0, 0, 1], port).into(),
        )
        .unwrap();
        let (n, c, o, by) = (udp.clone(), conns.clone(), open.clone(), bytes.clone());
        rt.spawn(async move {
            while let Some(i) = ep.accept().await {
                let (n, c, o, kind, by) =
                    (n.clone(), c.clone(), o.clone(), kind.clone(), by.clone());
                tokio::spawn(async move {
                    let Ok(q) = i.await else { return };
                    c.fetch_add(1, SeqCst);
                    o.lock().unwrap().push(q.clone());
                    let mut h: h3::server::Connection<_, bytes::Bytes> =
                        h3::server::Connection::new(h3_quinn::Connection::new(q.clone()))
                            .await
                            .unwrap();
                    while let Ok(Some(x)) = h.accept().await {
                        let (r, mut s) = x.resolve_request().await.unwrap();
                        let k = n.fetch_add(1, SeqCst);
                        assert!(
                            r.headers().get("connection").is_none()
                                && r.headers().get("host").is_none()
                        );
                        if !matches!(kind, Udp::DropFirst | Udp::RejectFirst) {
                            while let Ok(Some(mut d)) = s.recv_data().await {
                                by.fetch_add(bytes::Buf::remaining(&d), SeqCst);
                                bytes::Buf::advance(&mut d, 0);
                            }
                        }
                        match &kind {
                            Udp::DropFirst if k == 0 => {
                                q.close(0x100u32.into(), b"");
                                return;
                            }
                            Udp::RejectFirst if k == 0 => {
                                s.stop_sending(Code::H3_REQUEST_REJECTED);
                                s.stop_stream(Code::H3_REQUEST_REJECTED);
                                continue;
                            }
                            Udp::Slow(t) => tokio::time::sleep(Duration::from_secs(*t)).await,
                            Udp::Redirect(to) => {
                                s.send_response(
                                    http::Response::builder()
                                        .status(302)
                                        .header("location", to)
                                        .body(())
                                        .unwrap(),
                                )
                                .await
                                .unwrap();
                                s.finish().await.unwrap();
                                continue;
                            }
                            _ => {}
                        }
                        if kind == Udp::Trickle && k == 0 {
                            s.send_response(http::Response::new(())).await.unwrap();
                            s.send_data("u".into()).await.unwrap();
                            h.shutdown(0).await.unwrap();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(2)).await;
                                let _ = s.send_data("dp".into()).await;
                                let _ = s.finish().await;
                            });
                            continue;
                        }
                        s.send_response(http::Response::new(())).await.unwrap();
                        s.send_data("udp".into()).await.unwrap();
                        s.finish().await.unwrap();
                        if kind == Udp::GoAway && k == 0 {
                            h.shutdown(0).await.unwrap();
                        }
                    }
                });
            }
        });
    }
    drop(_g);
    Server {
        port,
        cert,
        tcp,
        udp,
        conns,
        bytes,
        open,
        _hole: hole,
        _rt: rt,
    }
}

#[derive(Default)]
pub struct Choice {
    /// The ports of servers that offered HTTP/3.
    heard: Mutex<Vec<u16>>,
    wait: Duration,
    /// How connections went.
    pub told: Mutex<Vec<&'static str>>,
    /// The proxies it was told of.
    pub via: Mutex<Vec<Option<String>>>,
}

impl reqwest::Http3Choice for Choice {
    fn wait(&self, s: reqwest::Http3Server<'_>) -> Option<Duration> {
        self.heard
            .lock()
            .unwrap()
            .iter()
            .any(|port| *port == s.port)
            .then_some(self.wait)
    }
    fn answered(&self, s: reqwest::Http3Server<'_>, h: &HeaderMap) {
        self.via.lock().unwrap().push(s.proxy.map(str::to_owned));
        if h.contains_key("alt-svc") {
            self.heard.lock().unwrap().push(s.port);
        }
    }
    fn connected(&self, s: reqwest::Http3Server<'_>) {
        self.via.lock().unwrap().push(s.proxy.map(str::to_owned));
        self.told.lock().unwrap().push("connected")
    }
    fn failed(&self, _: reqwest::Http3Server<'_>) {
        self.told.lock().unwrap().push("failed")
    }
}

struct Roots(Vec<rustls::pki_types::CertificateDer<'static>>);
impl Http3Tls for Roots {
    fn handshake(&self, _: &str, _: u16) -> Http3Handshaking {
        let mut r = rustls::RootCertStore::empty();
        r.add_parsable_certificates(self.0.clone());
        let c = rustls::ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(r)
            .with_no_client_auth();
        Box::pin(async { Ok(Http3Handshake::new(c, |m| m.map(|_| ()))) })
    }
}

/// A client trusting `servers` over HTTP/3, that takes `known` to have it and
/// waits `wait` milliseconds for a connection.
pub fn client(servers: &[&Server], known: &[&Server], wait: u64) -> (Client, Arc<Choice>) {
    let (b, c) = builder(servers, known, wait);
    (b.no_proxy().build().unwrap(), c)
}

pub fn builder(
    servers: &[&Server],
    known: &[&Server],
    wait: u64,
) -> (reqwest::blocking::ClientBuilder, Arc<Choice>) {
    let choice = Arc::new(Choice {
        wait: Duration::from_millis(wait),
        heard: Mutex::new(known.iter().map(|s| s.port).collect()),
        ..Default::default()
    });
    (
        Client::builder()
            .tls_danger_accept_invalid_certs(true)
            .http3_tls(Arc::new(Roots(
                servers.iter().map(|s| s.cert.clone()).collect(),
            )))
            .http3_choice(choice.clone()),
        choice,
    )
}

pub fn url(s: &Server) -> String {
    format!("https://127.0.0.1:{}/", s.port)
}

pub fn get(c: &Client, s: &Server) -> String {
    let r = c.get(url(s)).send().unwrap();
    let v = r.version();
    let t = r.text().unwrap();
    assert_eq!(v == Version::HTTP_3, t == "udp");
    t
}

/// Requests over TCP and over HTTP/3.
pub fn counts(s: &Server) -> (usize, usize) {
    (s.tcp.load(SeqCst), s.udp.load(SeqCst))
}
