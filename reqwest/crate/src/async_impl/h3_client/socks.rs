//! Picacho patch 0006: QUIC through a SOCKS5 proxy's UDP relay (RFC 1928
//! section 7), one association for each connection.

use crate::async_impl::h3_client::dns::resolve;
use crate::dns::DynResolver;
use crate::error::BoxError;
use crate::proxy::Intercepted;
use hyper_util::client::legacy::connect::dns::Name;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Endpoint, EndpointConfig, TokioRuntime, UdpPoller};
use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::task::{ready, Context, Poll};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpStream, UdpSocket};

/// The most a relayed datagram takes: what quinn asks servers for at most,
/// and its header. Longer ones are cut, so never decrypt.
const MAX_DATAGRAM: usize = 2048;

/// The address quinn knows a server by that the proxy looks up (TEST-NET-1,
/// RFC 5737). Nothing is sent there.
const NAMED: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));

/// A SOCKS5 proxy, with its credentials.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Proxy {
    /// `socks5` or `socks5h`, its host and port.
    label: String,
    host: String,
    port: u16,
    /// It looks names up (`socks5h`).
    remote_dns: bool,
    credentials: Option<(String, String)>,
}

impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

impl Proxy {
    /// `None` for a proxy that can't carry UDP.
    pub(crate) fn new(proxy: &Intercepted) -> Option<Self> {
        let uri = proxy.uri();
        let scheme = uri.scheme_str()?;
        let remote_dns = match scheme {
            "socks5" => false,
            "socks5h" => true,
            _ => return None,
        };
        let host = uri.host()?.trim_matches(|c| matches!(c, '[' | ']'));
        let port = uri.port_u16().unwrap_or(1080);
        #[cfg(feature = "socks")]
        let credentials = proxy
            .raw_auth()
            .map(|(user, password)| (user.to_owned(), password.to_owned()));
        #[cfg(not(feature = "socks"))]
        let credentials = None;
        Some(Self {
            label: format!("{scheme}://{host}:{port}"),
            host: host.to_owned(),
            port,
            remote_dns,
            credentials,
        })
    }

    /// Its URL, without credentials.
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    /// An endpoint for a connection to `host` and `port` through the proxy,
    /// and the address to connect it to.
    pub(crate) async fn open(
        &self,
        host: &str,
        port: u16,
        resolver: &mut DynResolver,
    ) -> Result<(Endpoint, SocketAddr), BoxError> {
        // As over TCP: the first address, where names are looked up here.
        let (peer, target) = match IpAddr::from_str(host) {
            Ok(ip) => (SocketAddr::new(ip, port), Target::Ip(ip)),
            Err(_) if self.remote_dns => {
                let length = u8::try_from(host.len()).map_err(|_| "name too long for SOCKS")?;
                let name = [&[3, length], host.as_bytes()].concat();
                (SocketAddr::new(NAMED, port), Target::Name(name))
            }
            Err(_) => {
                let found = resolve(resolver, Name::from_str(host)?).await?.next();
                let ip = found.ok_or("no addresses to connect to")?.ip();
                (SocketAddr::new(ip, port), Target::Ip(ip))
            }
        };
        let (control, relay) = self.associate(resolver).await?;
        let any: SocketAddr = if relay.is_ipv6() {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        };
        let socket = UdpSocket::bind(any).await?;
        // Only the relay's datagrams are taken.
        socket.connect(relay).await?;
        let socket = Arc::new(Relayed {
            socket,
            control: Mutex::new(control),
            received: Mutex::new(vec![0; MAX_DATAGRAM].into()),
            header: target.header(port),
            peer,
        });
        let endpoint = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            None,
            socket,
            Arc::new(TokioRuntime),
        )?;
        Ok((endpoint, peer))
    }

    /// Asks for a UDP relay: the connection it lasts as long as, and where
    /// it is.
    async fn associate(
        &self,
        resolver: &mut DynResolver,
    ) -> Result<(TcpStream, SocketAddr), BoxError> {
        let addrs: Vec<SocketAddr> = match IpAddr::from_str(&self.host) {
            Ok(ip) => vec![SocketAddr::new(ip, self.port)],
            Err(_) => resolve(resolver, Name::from_str(&self.host)?)
                .await?
                .map(|addr| SocketAddr::new(addr.ip(), self.port))
                .collect(),
        };
        let mut stream = TcpStream::connect(&addrs[..]).await?;
        stream.set_nodelay(true)?;

        let greeting: &[u8] = match self.credentials {
            Some(_) => &[5, 2, 0, 2],
            None => &[5, 1, 0],
        };
        stream.write_all(greeting).await?;
        let mut chosen = [0; 2];
        stream.read_exact(&mut chosen).await?;
        match (chosen, &self.credentials) {
            ([5, 0], _) => {}
            // RFC 1929
            ([5, 2], Some((user, password))) => {
                let long = |_| "credentials too long for SOCKS";
                let mut sign_in = vec![1, u8::try_from(user.len()).map_err(long)?];
                sign_in.extend(user.as_bytes());
                sign_in.push(u8::try_from(password.len()).map_err(long)?);
                sign_in.extend(password.as_bytes());
                stream.write_all(&sign_in).await?;
                let mut status = [0; 2];
                stream.read_exact(&mut status).await?;
                if status[1] != 0 {
                    return Err("SOCKS proxy refused the credentials".into());
                }
            }
            _ => return Err("SOCKS proxy wants another way to sign in".into()),
        }

        // From any address: a NAT may change this computer's.
        stream.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        let mut reply = [0; 4];
        stream.read_exact(&mut reply).await?;
        if reply[0] != 5 || reply[1] != 0 {
            return Err(format!("SOCKS proxy has no UDP relay (reply {})", reply[1]).into());
        }
        let ip: IpAddr = match reply[3] {
            1 => {
                let mut ip = [0; 4];
                stream.read_exact(&mut ip).await?;
                ip.into()
            }
            4 => {
                let mut ip = [0; 16];
                stream.read_exact(&mut ip).await?;
                IpAddr::from(ip).to_canonical()
            }
            _ => return Err("SOCKS proxy named its UDP relay in a way not known".into()),
        };
        let port = stream.read_u16().await?;
        // Proxies that don't know their own address say none, or one only
        // they can reach.
        let proxy = stream.peer_addr()?.ip().to_canonical();
        let ip = if ip.is_unspecified() || (ip.is_loopback() && !proxy.is_loopback()) {
            proxy
        } else {
            ip
        };
        Ok((stream, SocketAddr::new(ip, port)))
    }
}

enum Target {
    Ip(IpAddr),
    /// As SOCKS writes it.
    Name(Vec<u8>),
}

impl Target {
    /// What goes before each datagram.
    fn header(&self, port: u16) -> Vec<u8> {
        let mut header = vec![0, 0, 0];
        match self {
            Self::Ip(IpAddr::V4(ip)) => {
                header.push(1);
                header.extend(ip.octets());
            }
            Self::Ip(IpAddr::V6(ip)) => {
                header.push(4);
                header.extend(ip.octets());
            }
            Self::Name(name) => header.extend(name),
        }
        header.extend(port.to_be_bytes());
        header
    }
}

/// The datagram behind a relay's header; `None` for a fragment, which
/// nothing here asked for, or no such header.
fn unwrapped(datagram: &[u8]) -> Option<&[u8]> {
    let (&[_, _, fragment, kind], rest) = datagram.split_first_chunk()?;
    let address = match kind {
        1 => 4,
        4 => 16,
        3 => 1 + usize::from(*rest.first()?),
        _ => return None,
    };
    (fragment == 0).then(|| rest.get(address + 2..)).flatten()
}

/// A socket whose datagrams all go to one server, by the relay.
struct Relayed {
    socket: UdpSocket,
    /// The relay ends with it.
    control: Mutex<TcpStream>,
    received: Mutex<Box<[u8]>>,
    header: Vec<u8>,
    /// The server, as quinn knows it.
    peer: SocketAddr,
}

impl fmt::Debug for Relayed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Relayed").finish_non_exhaustive()
    }
}

impl AsyncUdpSocket for Relayed {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Writable(self))
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        let datagram = [&self.header[..], transmit.contents].concat();
        match self.socket.try_send(&datagram) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(e),
            // Lost, as datagrams may be: QUIC sends again, or gives up.
            _ => Ok(()),
        }
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            // Nothing more is said there until the proxy ends it.
            let mut said = [0; 64];
            let mut said = ReadBuf::new(&mut said);
            match Pin::new(&mut *control).poll_read(cx, &mut said) {
                Poll::Ready(Ok(())) if !said.filled().is_empty() => {}
                // Not `ConnectionReset`, which quinn skips to poll again.
                Poll::Ready(_) => return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into())),
                Poll::Pending => break,
            }
        }
        let mut received = self.received.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let mut buffer = ReadBuf::new(&mut received);
            if ready!(self.socket.poll_recv(cx, &mut buffer)).is_err() {
                // A datagram of ours that didn't get there.
                continue;
            }
            let Some(datagram) = unwrapped(buffer.filled()) else {
                continue;
            };
            let Some(to) = bufs[0].get_mut(..datagram.len()) else {
                continue;
            };
            to.copy_from_slice(datagram);
            meta[0] = RecvMeta {
                addr: self.peer,
                len: datagram.len(),
                stride: datagram.len(),
                ecn: None,
                dst_ip: None,
            };
            return Poll::Ready(Ok(1));
        }
    }

    /// Only its kind counts, for which servers can be reached: any here.
    fn local_addr(&self) -> io::Result<SocketAddr> {
        let any: IpAddr = if self.peer.is_ipv6() {
            Ipv6Addr::UNSPECIFIED.into()
        } else {
            Ipv4Addr::UNSPECIFIED.into()
        };
        Ok(SocketAddr::new(any, self.socket.local_addr()?.port()))
    }
}

/// Waits until a relayed socket can send.
#[derive(Debug)]
struct Writable(Arc<Relayed>);

impl UdpPoller for Writable {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.socket.poll_send_ready(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_headers_are_written_and_taken_off() {
        let v4 = Target::Ip("192.0.2.7".parse().unwrap()).header(443);
        assert_eq!(v4, [0, 0, 0, 1, 192, 0, 2, 7, 1, 187]);
        let name = Target::Name(b"\x03\x02ab".to_vec()).header(443);
        assert_eq!(name, [0, 0, 0, 3, 2, b'a', b'b', 1, 187]);
        let v6 = Target::Ip("2001:db8::1".parse().unwrap()).header(443);
        for header in [&v4, &name, &v6] {
            assert_eq!(
                unwrapped(&[header, &b"quic"[..]].concat()),
                Some(&b"quic"[..])
            );
            for end in 0..header.len() {
                assert_eq!(unwrapped(&header[..end]), None);
            }
        }
        assert_eq!(unwrapped(&[0, 0, 1, 1, 192, 0, 2, 7, 1, 187, 0]), None);
        assert_eq!(unwrapped(&[0, 0, 0, 9, 192, 0, 2, 7, 1, 187, 0]), None);
    }

    #[tokio::test]
    async fn a_reset_control_connection_ends_the_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut control = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (proxy, _) = listener.accept().await.unwrap();
        // Closing with something unread resets the connection.
        control.write_all(b"x").await.unwrap();
        proxy.peek(&mut [0; 1]).await.unwrap();
        drop(proxy);
        let relayed = Relayed {
            socket: UdpSocket::bind("127.0.0.1:0").await.unwrap(),
            control: Mutex::new(control),
            received: Mutex::new(vec![0; 64].into()),
            header: Vec::new(),
            peer: "127.0.0.1:1".parse().unwrap(),
        };
        let mut buffer = [0; 64];
        let mut bufs = [IoSliceMut::new(&mut buffer)];
        let mut meta = [RecvMeta::default()];
        let error = std::future::poll_fn(|cx| relayed.poll_recv(cx, &mut bufs, &mut meta))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
