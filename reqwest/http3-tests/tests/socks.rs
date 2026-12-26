//! Patch 0006: HTTP/3 through a SOCKS5 proxy's UDP relay.
mod common;
use common::*;
use http::Version;
use reqwest::blocking::Client;
use std::io;
use std::net::Ipv4Addr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Notify;

#[derive(Clone, Copy, PartialEq)]
enum Relay {
    Good,
    /// Doesn't have the command.
    Refuses,
    /// Has one that carries nothing.
    Drops,
    /// Gives 0.0.0.0 as its address.
    UnspecifiedAddress,
}

/// A SOCKS5 proxy for the user "u" with the password "p". All names lead to
/// 127.0.0.1.
struct Socks {
    port: u16,
    /// "tcp name:port" for each tunnel, "udp name:port" for each association.
    asked: Arc<Mutex<Vec<String>>>,
    /// Where the associations' datagrams come from.
    udp_ports: Arc<Mutex<Vec<u16>>>,
    /// Associations now.
    open: Arc<AtomicUsize>,
    /// Ends them.
    cut: Arc<Notify>,
    rt: tokio::runtime::Runtime,
}

/// What one connection to the proxy needs of it.
#[derive(Clone)]
struct Session {
    kind: Relay,
    asked: Arc<Mutex<Vec<String>>>,
    udp_ports: Arc<Mutex<Vec<u16>>>,
    open: Arc<AtomicUsize>,
    cut: Arc<Notify>,
}

fn socks(kind: Relay) -> Socks {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let session = Session {
        kind,
        asked: Arc::default(),
        udp_ports: Arc::default(),
        open: Arc::default(),
        cut: Arc::default(),
    };
    let sessions = session.clone();
    rt.spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(sessions.clone().serve(stream));
        }
    });
    Socks {
        port,
        asked: session.asked,
        udp_ports: session.udp_ports,
        open: session.open,
        cut: session.cut,
        rt,
    }
}

/// An address as SOCKS5 writes it (RFC 1928 section 5), and a port.
async fn address(from: &mut (impl AsyncReadExt + Unpin)) -> io::Result<(String, u16)> {
    let host = match from.read_u8().await? {
        1 => Ipv4Addr::from(from.read_u32().await?).to_string(),
        3 => {
            let mut name = vec![0; from.read_u8().await?.into()];
            from.read_exact(&mut name).await?;
            String::from_utf8(name).unwrap()
        }
        other => panic!("address type {other}"),
    };
    Ok((host, from.read_u16().await?))
}

impl Session {
    fn heard(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }

    async fn serve(self, mut stream: TcpStream) -> io::Result<()> {
        assert_eq!(stream.read_u8().await?, 5);
        let mut methods = vec![0; stream.read_u8().await?.into()];
        stream.read_exact(&mut methods).await?;
        assert!(methods.contains(&2));
        stream.write_all(&[5, 2]).await?;
        let mut sign_in = [0; 5];
        stream.read_exact(&mut sign_in).await?;
        assert_eq!(&sign_in, b"\x01\x01u\x01p");
        stream.write_all(&[1, 0]).await?;

        let mut request = [0; 3];
        stream.read_exact(&mut request).await?;
        let (host, port) = address(&mut stream).await?;
        match request[1] {
            1 => {
                self.heard(format!("tcp {host}:{port}"));
                let mut server = TcpStream::connect(("127.0.0.1", port)).await?;
                stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                tokio::io::copy_bidirectional(&mut stream, &mut server).await?;
                Ok(())
            }
            3 if self.kind == Relay::Refuses => {
                self.heard("refused".into());
                stream.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await
            }
            3 => {
                self.open.fetch_add(1, SeqCst);
                let ended = self.relay(stream).await;
                self.open.fetch_sub(1, SeqCst);
                ended
            }
            other => panic!("command {other}"),
        }
    }

    /// Relays datagrams until the client's connection, or `cut`, ends it.
    async fn relay(&self, mut control: TcpStream) -> io::Result<()> {
        let inside = UdpSocket::bind("127.0.0.1:0").await?;
        let outside = UdpSocket::bind("127.0.0.1:0").await?;
        let seen = outside.local_addr()?.port();
        self.udp_ports.lock().unwrap().push(seen);
        let here = if self.kind == Relay::UnspecifiedAddress {
            Ipv4Addr::UNSPECIFIED
        } else {
            Ipv4Addr::LOCALHOST
        };
        let bound = inside.local_addr()?.port().to_be_bytes();
        let reply = [&[5, 0, 0, 1][..], &here.octets(), &bound].concat();
        control.write_all(&reply).await?;

        let (mut sent, mut answered) = ([0; 4096], [0; 4096]);
        let mut client = None;
        loop {
            tokio::select! {
                _ = control.read_u8() => return Ok(()),
                _ = self.cut.notified() => return Ok(()),
                received = inside.recv_from(&mut sent) => {
                    let (length, from) = received?;
                    let mut datagram = &sent[3..length];
                    let (host, port) = address(&mut datagram).await?;
                    if client.replace(from).is_none() {
                        self.heard(format!("udp {host}:{port}"));
                    }
                    if self.kind != Relay::Drops {
                        outside.send_to(datagram, ("127.0.0.1", port)).await?;
                    }
                }
                received = outside.recv_from(&mut answered) => {
                    let (length, from) = received?;
                    let port = from.port().to_be_bytes();
                    let header = [&[0, 0, 0, 1, 127, 0, 0, 1][..], &port].concat();
                    let datagram = [&header, &answered[..length]].concat();
                    if let Some(client) = client {
                        inside.send_to(&datagram, client).await?;
                    }
                }
            }
        }
    }
}

fn through(s: &Server, p: &Socks, scheme: &str, wait: u64) -> (Client, Arc<Choice>) {
    let (b, c) = builder(&[s], &[s], wait);
    (
        b.proxy(reqwest::Proxy::all(format!("{scheme}://u:p@127.0.0.1:{}", p.port)).unwrap())
            .build()
            .unwrap(),
        c,
    )
}

#[test]
fn socks_relays_http3_by_name() {
    for kind in [Relay::Good, Relay::UnspecifiedAddress] {
        let s = server(Udp::Good);
        let p = socks(kind);
        let (c, told) = through(&s, &p, "socks5h", 2000);
        for _ in 0..3 {
            let r = c
                .get(format!("https://named.test:{}/", s.port))
                .send()
                .unwrap();
            assert_eq!(
                (r.version(), r.text().unwrap()),
                (Version::HTTP_3, "udp".into())
            );
        }
        assert_eq!(
            *p.asked.lock().unwrap(),
            [format!("udp named.test:{}", s.port)]
        );
        assert_eq!(counts(&s), (0, 3));
        assert_eq!(
            s.open.lock().unwrap()[0].remote_address().port(),
            p.udp_ports.lock().unwrap()[0],
            "the server sees only the relay"
        );
        assert_eq!(
            *told.via.lock().unwrap(),
            [Some(format!("socks5h://127.0.0.1:{}", p.port))]
        );
    }
}

#[test]
fn socks_relays_big_bodies() {
    let s = server(Udp::Good);
    let p = socks(Relay::Good);
    let (c, _) = through(&s, &p, "socks5h", 2000);
    let r = c.post(url(&s)).body(vec![b'x'; 3_000_000]).send().unwrap();
    assert_eq!(r.text().unwrap(), "udp");
    assert_eq!(counts(&s), (0, 1));
}

#[test]
fn socks_with_names_looked_up_here() {
    let s = server(Udp::Good);
    let p = socks(Relay::Good);
    let (b, _) = builder(&[&s], &[&s], 2000);
    let c = b
        .resolve("named.test", ([127, 0, 0, 1], 0).into())
        .proxy(reqwest::Proxy::all(format!("socks5://u:p@127.0.0.1:{}", p.port)).unwrap())
        .build()
        .unwrap();
    assert_eq!(
        c.get(format!("https://named.test:{}/", s.port))
            .send()
            .unwrap()
            .text()
            .unwrap(),
        "udp"
    );
    assert_eq!(
        *p.asked.lock().unwrap(),
        [format!("udp 127.0.0.1:{}", s.port)]
    );
}

#[test]
fn without_udp_the_same_proxy_is_used_over_tcp() {
    for kind in [Relay::Refuses, Relay::Drops] {
        let s = server(Udp::Good);
        let p = socks(kind);
        let (c, told) = through(&s, &p, "socks5h", 500);
        assert_eq!(
            c.get(format!("https://named.test:{}/", s.port))
                .send()
                .unwrap()
                .text()
                .unwrap(),
            "tcp"
        );
        let asked = p.asked.lock().unwrap().clone();
        assert_eq!(asked.last().unwrap(), &format!("tcp named.test:{}", s.port));
        assert_eq!(asked.len(), 2);
        std::thread::sleep(Duration::from_secs(11));
        assert_eq!(*told.told.lock().unwrap(), ["failed"]);
        assert_eq!(
            (counts(&s), s.conns.load(SeqCst)),
            ((1, 0), 0),
            "never straight there"
        );
        std::thread::sleep(Duration::from_secs(8));
        assert_eq!(p.open.load(SeqCst), 0);
    }
}

#[test]
fn other_proxies_arent_asked_about() {
    let s = server(Udp::Good);
    let (b, told) = builder(&[&s], &[&s], 500);
    let c = b
        .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
        .build()
        .unwrap();
    assert!(c.get(url(&s)).send().is_err());
    assert!(told.told.lock().unwrap().is_empty());
    assert_eq!(s.conns.load(SeqCst), 0);
}

#[test]
fn a_new_proxy_gets_its_own_connection() {
    let s = server(Udp::Good);
    let (p, q) = (socks(Relay::Good), socks(Relay::Good));
    let which = Arc::new(AtomicUsize::new(0));
    let (w, ports) = (which.clone(), [p.port, q.port]);
    let (b, _) = builder(&[&s], &[&s], 2000);
    let c = b
        .proxy(reqwest::Proxy::custom(move |_| match w.load(SeqCst) {
            2 => None,
            n => Some(format!("socks5h://u:p@127.0.0.1:{}", ports[n])),
        }))
        .build()
        .unwrap();
    for n in 0..3 {
        which.store(n, SeqCst);
        assert_eq!(get(&c, &s), "udp");
        assert_eq!(s.conns.load(SeqCst), n + 1);
    }
    assert_eq!(
        (p.asked.lock().unwrap().len(), q.asked.lock().unwrap().len()),
        (1, 1)
    );
}

#[test]
fn a_relay_that_ends_ends_the_connection() {
    let s = server(Udp::Slow(8));
    let p = socks(Relay::Good);
    let (c, _) = through(&s, &p, "socks5h", 2000);
    let t = Instant::now();
    let cut = p.cut.clone();
    p.rt.spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        cut.notify_waiters();
    });
    assert!(c.get(url(&s)).send().is_err());
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    assert_eq!(c.get(url(&s)).send().unwrap().text().unwrap(), "udp");
    assert_eq!(p.asked.lock().unwrap().len(), 2);
}
