use crate::async_impl::h3_client::dns::resolve;
use crate::async_impl::h3_client::socks::Proxy;
use crate::dns::DynResolver;
use crate::error::BoxError;
use crate::tls::{Http3Handshake, Http3Tls, TlsInfo, Version};
use bytes::Bytes;
use h3::client::SendRequest;
use h3_quinn::{Connection, OpenStreams};
use http::Uri;
use hyper_util::client::legacy::connect::dns::Name;
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Endpoint, TransportConfig};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type H3Connection = (
    h3::client::Connection<Connection, Bytes>,
    SendRequest<OpenStreams, Bytes>,
);

const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);

/// H3 Client Config
#[derive(Clone)]
pub(crate) struct H3ClientConfig {
    /// Set the maximum HTTP/3 header size this client is willing to accept.
    ///
    /// See [header size constraints] section of the specification for details.
    ///
    /// [header size constraints]: https://www.rfc-editor.org/rfc/rfc9114.html#name-header-size-constraints
    ///
    /// Please see docs in [`Builder`] in [`h3`].
    ///
    /// [`Builder`]: https://docs.rs/h3/latest/h3/client/struct.Builder.html#method.max_field_section_size
    pub(crate) max_field_section_size: Option<u64>,

    /// Enable whether to send HTTP/3 protocol grease on the connections.
    ///
    /// Just like in HTTP/2, HTTP/3 also uses the concept of "grease"
    ///
    /// to prevent potential interoperability issues in the future.
    /// In HTTP/3, the concept of grease is used to ensure that the protocol can evolve
    /// and accommodate future changes without breaking existing implementations.
    ///
    /// Please see docs in [`Builder`] in [`h3`].
    ///
    /// [`Builder`]: https://docs.rs/h3/latest/h3/client/struct.Builder.html#method.send_grease
    pub(crate) send_grease: Option<bool>,
}

impl Default for H3ClientConfig {
    fn default() -> Self {
        Self {
            max_field_section_size: None,
            send_grease: None,
        }
    }
}

/// Picacho patch 0004: where a connection's TLS settings come from.
pub(crate) enum H3Tls {
    /// The same for every connection.
    Fixed(rustls::ClientConfig),
    /// Asked for each (`ClientBuilder::http3_tls`).
    EachConnection(Arc<dyn Http3Tls>),
}

#[derive(Clone)]
enum Tls {
    Fixed(ClientConfig),
    EachConnection(Arc<dyn Http3Tls>, Arc<TransportConfig>),
}

#[derive(Clone)]
pub(crate) struct H3Connector {
    resolver: DynResolver,
    // Picacho patch 0004: opened for the first connection, as most clients
    // never make one.
    endpoint: Arc<Mutex<Option<Endpoint>>>,
    tls: Tls,
    client_config: H3ClientConfig,
    local_addr: Option<IpAddr>,
    connect_timeout: Option<Duration>,
}

fn quic_config(
    tls: rustls::ClientConfig,
    transport: Arc<TransportConfig>,
) -> Result<ClientConfig, BoxError> {
    let mut config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    // FIXME: Replace this when there is a setter.
    config.transport_config(transport);
    Ok(config)
}

fn open_endpoint(local_addr: Option<IpAddr>) -> std::io::Result<Endpoint> {
    match local_addr {
        // Pipe the local address through to the endpoint creation
        Some(ip) => Endpoint::client(SocketAddr::new(ip, 0)),
        // Picacho patch 0004: IPv4 alone where the system has no IPv6.
        None => Endpoint::client((Ipv6Addr::UNSPECIFIED, 0).into())
            .or_else(|_| Endpoint::client((Ipv4Addr::UNSPECIFIED, 0).into())),
    }
}

/// What `connection` says of its TLS. quinn doesn't tell the cipher suite.
fn tls_info(connection: &quinn::Connection) -> TlsInfo {
    let peer_certificate = connection
        .peer_identity()
        .and_then(|identity| {
            identity
                .downcast::<Vec<rustls_pki_types::CertificateDer<'static>>>()
                .ok()
        })
        .and_then(|chain| chain.first().map(|leaf| leaf.to_vec()));
    TlsInfo {
        peer_certificate,
        version: Some(Version::TLS_1_3),
        cipher: None,
    }
}

impl H3Connector {
    pub fn new(
        resolver: DynResolver,
        tls: H3Tls,
        local_addr: Option<IpAddr>,
        transport_config: TransportConfig,
        client_config: H3ClientConfig,
        connect_timeout: Option<Duration>,
    ) -> Result<H3Connector, BoxError> {
        let transport = Arc::new(transport_config);
        let tls = match tls {
            H3Tls::Fixed(tls) => Tls::Fixed(quic_config(tls, transport)?),
            H3Tls::EachConnection(tls) => Tls::EachConnection(tls, transport),
        };

        Ok(Self {
            resolver,
            endpoint: Arc::default(),
            tls,
            client_config,
            local_addr,
            connect_timeout,
        })
    }

    fn endpoint(&self) -> std::io::Result<Endpoint> {
        let mut kept = self.endpoint.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(endpoint) = &*kept {
            return Ok(endpoint.clone());
        }
        let endpoint = open_endpoint(self.local_addr)?;
        *kept = Some(endpoint.clone());
        Ok(endpoint)
    }

    pub(super) async fn connect(
        &mut self,
        dest: Uri,
        proxy: Option<&Proxy>,
    ) -> Result<(H3Connection, Option<TlsInfo>), BoxError> {
        let host = dest
            .host()
            .ok_or("destination must have a host")?
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = dest.port_u16().unwrap_or(443);

        let (quic, finished) = match self.tls.clone() {
            Tls::Fixed(config) => (config, None),
            Tls::EachConnection(tls, transport) => {
                let Http3Handshake {
                    mut config,
                    finished,
                } = tls.handshake(host, port).await?;
                config.alpn_protocols = vec![b"h3".to_vec()];
                config.enable_early_data = false;
                (quic_config(config, transport)?, Some(finished))
            }
        };

        // Picacho patch 0004: the client's connect timeout, without which a
        // network dropping UDP holds a request until QUIC's idle timeout.
        let timeout = self.connect_timeout;
        let connecting = self.look_up_and_connect(host, port, quic, proxy);
        let made = match timeout {
            Some(timeout) => tokio::time::timeout(timeout, connecting)
                .await
                .unwrap_or_else(|_| Err(crate::error::TimedOut.into())),
            None => connecting.await,
        };
        match (made, finished) {
            (Ok((connection, info)), None) => Ok((connection, Some(info))),
            (Ok((connection, info)), Some(finished)) => {
                finished(Ok(&info))?;
                Ok((connection, Some(info)))
            }
            (Err(e), None) => Err(e),
            (Err(e), Some(finished)) => {
                finished(Err(e))?;
                Err("HTTP/3 connection failed".into())
            }
        }
    }

    async fn look_up_and_connect(
        &mut self,
        host: &str,
        port: u16,
        quic: ClientConfig,
        proxy: Option<&Proxy>,
    ) -> Result<(H3Connection, TlsInfo), BoxError> {
        if let Some(proxy) = proxy {
            // The endpoint, and the relay with it, ends with the connection.
            let (endpoint, peer) = proxy.open(host, port, &mut self.resolver).await?;
            return Self::try_addresses_static(
                &endpoint,
                &quic,
                &[peer],
                host,
                &self.client_config,
            )
            .await;
        }
        let addrs = if let Some(addr) = IpAddr::from_str(host).ok() {
            // If the host is already an IP address, skip resolving.
            vec![SocketAddr::new(addr, port)]
        } else {
            let addrs = resolve(&mut self.resolver, Name::from_str(host)?).await?;
            let addrs = addrs.map(|mut addr| {
                addr.set_port(port);
                addr
            });
            addrs.collect()
        };

        self.remote_connect(addrs, host, quic).await
    }

    async fn remote_connect(
        &mut self,
        addrs: Vec<SocketAddr>,
        server_name: &str,
        quic: ClientConfig,
    ) -> Result<(H3Connection, TlsInfo), BoxError> {
        let endpoint = self.endpoint()?;
        if addrs.is_empty() {
            return Err("no addresses to connect to".into());
        }

        let (mut ipv6_addrs, mut ipv4_addrs): (Vec<SocketAddr>, Vec<SocketAddr>) =
            addrs.into_iter().partition(|addr| addr.is_ipv6());

        if let Some(local_ip) = self.local_addr {
            if local_ip.is_ipv6() {
                ipv4_addrs.clear();
            } else {
                ipv6_addrs.clear();
            }
        }

        if ipv6_addrs.is_empty() {
            return Self::try_addresses_static(
                &endpoint,
                &quic,
                &ipv4_addrs,
                server_name,
                &self.client_config,
            )
            .await;
        }
        if ipv4_addrs.is_empty() {
            return Self::try_addresses_static(
                &endpoint,
                &quic,
                &ipv6_addrs,
                server_name,
                &self.client_config,
            )
            .await;
        }

        let client_config = self.client_config.clone();

        if self.local_addr.is_some() {
            return match Self::try_addresses_static(
                &endpoint,
                &quic,
                &ipv6_addrs,
                server_name,
                &client_config,
            )
            .await
            {
                Ok(conn) => Ok(conn),
                Err(_) => {
                    Self::try_addresses_static(
                        &endpoint,
                        &quic,
                        &ipv4_addrs,
                        server_name,
                        &client_config,
                    )
                    .await
                }
            };
        }

        Self::try_addresses_happy_eyeballs(
            &endpoint,
            &quic,
            &ipv6_addrs,
            &ipv4_addrs,
            server_name,
            &client_config,
        )
        .await
    }

    async fn try_addresses_static(
        endpoint: &Endpoint,
        quic: &ClientConfig,
        addrs: &[SocketAddr],
        server_name: &str,
        client_config: &H3ClientConfig,
    ) -> Result<(H3Connection, TlsInfo), BoxError> {
        let mut last_err: Option<BoxError> = None;

        for addr in addrs {
            match endpoint.connect_with(quic.clone(), *addr, server_name) {
                Ok(connecting) => match connecting.await {
                    Ok(new_conn) => {
                        let info = tls_info(&new_conn);
                        let quinn_conn = Connection::new(new_conn);
                        let mut h3_client_builder = h3::client::builder();
                        if let Some(max_field_section_size) = client_config.max_field_section_size {
                            h3_client_builder.max_field_section_size(max_field_section_size);
                        }
                        if let Some(send_grease) = client_config.send_grease {
                            h3_client_builder.send_grease(send_grease);
                        }
                        return Ok((h3_client_builder.build(quinn_conn).await?, info));
                    }
                    Err(e) => {
                        last_err = Some(Box::new(e) as BoxError);
                    }
                },
                Err(e) => {
                    last_err = Some(Box::new(e) as BoxError);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| "no addresses available".into()))
    }

    async fn try_addresses_happy_eyeballs(
        endpoint: &Endpoint,
        quic: &ClientConfig,
        ipv6_addrs: &[SocketAddr],
        ipv4_addrs: &[SocketAddr],
        server_name: &str,
        client_config: &H3ClientConfig,
    ) -> Result<(H3Connection, TlsInfo), BoxError> {
        let ipv6_connect =
            Self::try_addresses_static(endpoint, quic, ipv6_addrs, server_name, client_config);
        tokio::pin!(ipv6_connect);

        let delay = tokio::time::sleep(HAPPY_EYEBALLS_DELAY);
        tokio::pin!(delay);

        tokio::select! {
            result = &mut ipv6_connect => {
                return match result {
                    Ok(conn) => Ok(conn),
                    Err(_) => {
                        Self::try_addresses_static(endpoint, quic, ipv4_addrs, server_name, client_config).await
                    }
                };
            }
            _ = &mut delay => {}
        }

        let ipv4_connect =
            Self::try_addresses_static(endpoint, quic, ipv4_addrs, server_name, client_config);
        tokio::pin!(ipv4_connect);

        let wait_for_ipv6 = tokio::select! {
            result = &mut ipv6_connect => {
                match result {
                    Ok(conn) => return Ok(conn),
                    Err(_) => false,
                }
            }
            result = &mut ipv4_connect => {
                match result {
                    Ok(conn) => return Ok(conn),
                    Err(_) => true,
                }
            }
        };

        if wait_for_ipv6 {
            ipv6_connect.await
        } else {
            ipv4_connect.await
        }
    }
}
