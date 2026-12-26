//! Patch 0004: which HTTP/3 requests are sent again, and that a client that
//! sends none opens no UDP socket.
use h3::error::Code;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
#[derive(Clone, Copy, PartialEq)]
enum Does {
    Reject,
    CloseAfterRequest,
    Internal,
    GoAway,
}

struct Server {
    port: u16,
    conns: Arc<AtomicUsize>,
    reqs: Arc<AtomicUsize>,
    tls: rustls::ClientConfig,
    _rt: tokio::runtime::Runtime,
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// Misbehaves on the first connection's first request (GoAway: after answering it).
fn server(does: Does) -> Server {
    let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let cert = key.cert.der().clone();
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
        )
        .unwrap();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    let client = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let ep = {
        let _g = rt.enter();
        quinn::Endpoint::server(
            quinn::ServerConfig::with_crypto(Arc::new(
                quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap(),
            )),
            ([127, 0, 0, 1], 0).into(),
        )
        .unwrap()
    };
    let (conns, reqs) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let port = ep.local_addr().unwrap().port();
    let (c, r) = (conns.clone(), reqs.clone());
    rt.spawn(async move {
        while let Some(i) = ep.accept().await {
            let (c, r) = (c.clone(), r.clone());
            tokio::spawn(async move {
                let q = i.await.unwrap();
                c.fetch_add(1, SeqCst);
                let mut h: h3::server::Connection<_, bytes::Bytes> =
                    h3::server::Connection::new(h3_quinn::Connection::new(q.clone()))
                        .await
                        .unwrap();
                while let Ok(Some(x)) = h.accept().await {
                    let (_, mut s) = x.resolve_request().await.unwrap();
                    let n = r.fetch_add(1, SeqCst);
                    if n == 0 && does == Does::Reject {
                        s.stop_sending(Code::H3_REQUEST_REJECTED);
                        s.stop_stream(Code::H3_REQUEST_REJECTED);
                        continue;
                    }
                    if n == 0 && does == Does::Internal {
                        s.stop_sending(Code::H3_INTERNAL_ERROR);
                        s.stop_stream(Code::H3_INTERNAL_ERROR);
                        continue;
                    }
                    if n == 0 && does == Does::CloseAfterRequest {
                        q.close(0x100u32.into(), b"");
                        return;
                    }
                    s.send_response(http::Response::new(())).await.unwrap();
                    s.finish().await.unwrap();
                    if n == 0 && does == Does::GoAway {
                        h.shutdown(0).await.unwrap();
                    }
                }
            });
        }
    });
    Server {
        port,
        conns,
        reqs,
        tls: client,
        _rt: rt,
    }
}

fn client(s: &Server) -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .tls_backend_preconfigured(s.tls.clone())
        .build()
        .unwrap()
}

fn post(c: &reqwest::blocking::Client, s: &Server) -> bool {
    c.post(format!("https://127.0.0.1:{}/", s.port))
        .body("x")
        .version(http::Version::HTTP_3)
        .send()
        .map_err(|e| eprintln!("{e:?}"))
        .is_ok()
}

#[test]
fn a_rejected_request_is_sent_again() {
    let s = server(Does::Reject);
    assert!(post(&client(&s), &s));
    assert_eq!(s.reqs.load(SeqCst), 2);
}

#[test]
fn a_failed_one_isnt() {
    for d in [Does::Internal, Does::CloseAfterRequest] {
        let s = server(d);
        let c = client(&s);
        assert!(!post(&c, &s));
        assert_eq!(s.reqs.load(SeqCst), 1);
        assert!(post(&c, &s));
        assert_eq!(s.reqs.load(SeqCst), 2);
    }
}

#[test]
fn a_closing_connection_is_replaced() {
    let s = server(Does::GoAway);
    let c = client(&s);
    assert!(post(&c, &s));
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(post(&c, &s));
    assert_eq!((s.reqs.load(SeqCst), s.conns.load(SeqCst)), (2, 2));
}

/// Counts the process's sockets, so nothing else may run: `--test-threads=1`.
#[cfg(target_os = "linux")]
#[test]
fn unused_clients_open_no_socket() {
    let s = server(Does::Reject);
    let udp = || {
        let mine: Vec<_> = std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|f| std::fs::read_link(f.unwrap().path()).ok())
            .map(|l| l.display().to_string())
            .collect();
        ["/proc/self/net/udp", "/proc/self/net/udp6"]
            .iter()
            .flat_map(|p| {
                std::fs::read_to_string(p)
                    .unwrap_or_default()
                    .lines()
                    .skip(1)
                    .map(|l| l.split_whitespace().nth(9).unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
            .filter(|i| mine.contains(&format!("socket:[{i}]")))
            .count()
    };
    let before = udp();
    let c = client(&s);
    assert_eq!(udp(), before);
    post(&c, &s);
    assert_eq!(udp(), before + 1);
}
