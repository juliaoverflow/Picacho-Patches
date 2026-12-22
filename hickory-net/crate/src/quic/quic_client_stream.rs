// Copyright 2015-2022 Benjamin Fry <benjaminfry@me.com>
//
// Licensed under the Apache License, Version 2.0, <LICENSE-APACHE or
// https://apache.org/licenses/LICENSE-2.0> or the MIT license <LICENSE-MIT or
// https://opensource.org/licenses/MIT>, at your option. This file may not be
// copied, modified, or distributed except according to those terms.

use core::{
    fmt::{self, Display},
    future::Future,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use futures_util::stream::Stream;
use quinn::{
    ClientConfig, Connection, ConnectionError, Endpoint, TransportConfig, VarInt,
    crypto::rustls::QuicClientConfig,
};
use rustls::client::Resumption;
use tokio::time::timeout;

use crate::{
    error::NetError,
    proto::{
        ProtoError,
        op::{DnsRequest, DnsResponse, Edns, Message},
        rr::{
            RecordType,
            rdata::opt::{EdnsCode, EdnsOption},
        },
    },
    quic::quic_stream::{DoqErrorCode, QuicStream},
    runtime::{RuntimeProvider, Spawn},
    tls::client_config,
    udp::UdpSocket,
    xfer::{CONNECT_TIMEOUT, DnsExchange, DnsRequestSender, DnsResponseStream},
};

use super::{
    address_toward, quic_config, quic_stream,
    servers::{Attempt, Server},
};

/// A DNS client connection for DNS-over-QUIC
#[must_use = "futures do nothing unless polled"]
#[derive(Clone)]
pub struct QuicClientStream {
    quic_connection: Connection,
    server_name: Arc<str>,
    name_server: SocketAddr,
    is_shutdown: bool,
    request_timeout: Option<Duration>,
    /// This computer's address toward the server when the connection was made.
    pub(super) connected_from: Option<IpAddr>,
    /// When the server was last heard from: its last answer, or the handshake.
    pub(super) heard: Arc<Mutex<Instant>>,
}

impl Display for QuicClientStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
        write!(formatter, "QUIC({},{})", self.name_server, self.server_name)
    }
}

impl QuicClientStream {
    /// Builder for QuicClientStream
    pub fn builder() -> QuicClientStreamBuilder {
        QuicClientStreamBuilder::default()
    }

    /// Whether this computer has another address toward the server than when it connected.
    fn has_moved(&self) -> bool {
        let now = address_toward(self.name_server).map(|address| address.ip());
        now.is_some() && self.connected_from.is_some() && now != self.connected_from
    }

    /// Whether the connection idled out, or is about to: RFC 9250 section 4.4 has a query then sent
    /// over a new one.
    fn has_idled(&self) -> bool {
        let heard = *self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let idle = heard.elapsed();
        let server = Server {
            at: self.name_server,
            name: self.server_name.clone(),
            from: self.connected_from,
        };
        if let Some(ConnectionError::TimedOut) = self.quic_connection.close_reason() {
            server.idled_out(idle);
            return true;
        }
        server.may_idle_out(idle)
    }

    async fn inner_send(
        connection: Connection,
        heard: Arc<Mutex<Instant>>,
        message: DnsRequest,
    ) -> Result<DnsResponse, NetError> {
        let mut message = message.into_parts().0;
        pad(&mut message)?;

        let zone_transfer = message
            .queries
            .iter()
            .any(|query| matches!(query.query_type(), RecordType::AXFR | RecordType::IXFR));

        let (send_stream, recv_stream) = connection.open_bi().await.map_err(NetError::from)?;

        // RFC: The mapping specified here requires that the client selects a separate
        //  QUIC stream for each query. The server then uses the same stream to provide all the response messages for that query.
        let mut transaction = Transaction {
            stream: QuicStream::new(send_stream, recv_stream),
            done: false,
        };

        let result = transaction.run(message).await;
        if result.is_ok() {
            *heard.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        }
        let violation = match &result {
            // Only a zone transfer has more than one response.
            Ok(_) if !zone_transfer && transaction.stream.has_more() => {
                Some("more than one response to a query")
            }
            // Specific to TCP, and forbidden here (RFC 9250 section 5.5.2).
            Ok(response) if has_keepalive(response) => Some("edns-tcp-keepalive over QUIC"),
            Ok(_) => None,
            Err(error) => is_protocol_error(error).then_some(""),
        };
        let Some(violation) = violation else {
            return result;
        };
        connection.close(DoqErrorCode::ProtocolError.into(), b"");
        result.and(Err(NetError::from(violation)))
    }
}

/// A query on its stream, which is cancelled when dropped before it's answered.
struct Transaction {
    stream: QuicStream,
    done: bool,
}

impl Transaction {
    async fn run(&mut self, message: Message) -> Result<DnsResponse, NetError> {
        self.stream.send(message).await?;

        // The client MUST send the DNS query over the selected stream,
        // and MUST indicate through the STREAM FIN mechanism that no further data will be sent on that stream.
        self.stream.finish().await?;

        let response = self.stream.receive().await?;
        self.done = true;
        Ok(response)
    }
}

impl Drop for Transaction {
    /// RFC 9250 section 4.3.1. quinn would stop the stream with DOQ_NO_ERROR, and end a query
    /// written in part as if it were whole.
    fn drop(&mut self) {
        if self.done {
            return;
        }
        // Either side may be over already.
        let _ = self.stream.reset(DoqErrorCode::RequestCancelled);
        let _ = self.stream.stop(DoqErrorCode::RequestCancelled);
    }
}

fn has_keepalive(response: &DnsResponse) -> bool {
    let edns = response.edns.as_ref();
    edns.is_some_and(|edns| edns.option(EdnsCode::Keepalive).is_some())
}

/// Whether the server broke the protocol, for which RFC 9250 section 4.3.3 has the connection
/// closed.
///
/// A response that can't be parsed isn't counted: its records are a zone's, whose owner would
/// get to end the connection for every other query.
fn is_protocol_error(error: &NetError) -> bool {
    matches!(
        error,
        NetError::QuicMessageIdNot0(_)
            | NetError::QuinnReadError(quinn::ReadExactError::FinishedEarly(_))
            | NetError::QuinnWriteError(quinn::WriteError::Stopped(_))
    )
}

/// What RFC 8467 section 4.1 recommends the lengths of queries be brought to a multiple of.
const PADDING_BLOCK: usize = 128;

/// Pads a query with the EDNS(0) Padding option (RFC 7830), as RFC 9250 section 5.4 requires.
///
/// Left as they are: a query that has the option already, and a signed one, whose signature
/// covers the options.
fn pad(message: &mut Message) -> Result<(), ProtoError> {
    /// An option's code and length, before its data.
    const OPTION_HEADER: usize = 4;

    let padded = |edns: &Edns| edns.option(EdnsCode::Padding).is_some();
    if message.signature.is_some() || message.edns.as_ref().is_some_and(padded) {
        return Ok(());
    }

    message.edns.get_or_insert_with(Edns::new);
    let len = message.to_vec()?.len() + OPTION_HEADER;
    let padding = len.next_multiple_of(PADDING_BLOCK) - len;
    if len + padding > usize::from(u16::MAX) {
        return Ok(());
    }

    if let Some(edns) = &mut message.edns {
        edns.options_mut().insert(EdnsOption::Unknown(
            EdnsCode::Padding.into(),
            vec![0; padding],
        ));
    }
    Ok(())
}

impl DnsRequestSender for QuicClientStream {
    /// The send loop for QUIC in DNS stipulates that a new QUIC "stream" should be opened and use for sending data.
    ///
    /// It should be closed after receiving the response. TODO: AXFR/IXFR support...
    ///
    /// ```text
    /// RFC 9250    DNS over Dedicated QUIC Connections
    ///
    /// 4.2.  Stream Mapping and Usage
    ///
    ///    The mapping of DNS traffic over QUIC streams takes advantage of the
    ///    QUIC stream features detailed in Section 2 of [RFC9000], the QUIC
    ///    transport specification.
    ///
    ///    DNS query/response traffic [RFC1034] [RFC1035] follows a simple
    ///    pattern in which the client sends a query, and the server provides
    ///    one or more responses (multiple responses can occur in zone
    ///    transfers).
    ///
    ///    The mapping specified here requires that the client select a separate
    ///    QUIC stream for each query.  The server then uses the same stream to
    ///    provide all the response messages for that query.  In order for
    ///    multiple responses to be parsed, a 2-octet length field is used in
    ///    exactly the same way as the 2-octet length field defined for DNS over
    ///    TCP [RFC1035].  The practical result of this is that the content of
    ///    each QUIC stream is exactly the same as the content of a TCP
    ///    connection that would manage exactly one query.
    ///
    ///    All DNS messages (queries and responses) sent over DoQ connections
    ///    MUST be encoded as a 2-octet length field followed by the message
    ///    content as specified in [RFC1035].
    ///
    ///    The client MUST select the next available client-initiated
    ///    bidirectional stream for each subsequent query on a QUIC connection,
    ///    in conformance with the QUIC transport specification [RFC9000].
    ///    Packet losses and other network events might cause queries to arrive
    ///    in a different order.  Servers SHOULD process queries as they arrive,
    ///    as not doing so would cause unnecessary delays.
    ///
    ///    The client MUST send the DNS query over the selected stream and MUST
    ///    indicate through the STREAM FIN mechanism that no further data will
    ///    be sent on that stream.
    ///
    ///    The server MUST send the response(s) on the same stream and MUST
    ///    indicate, after the last response, through the STREAM FIN mechanism
    ///    that no further data will be sent on that stream.
    ///
    ///    Therefore, a single DNS transaction consumes a single bidirectional
    ///    client-initiated stream.  This means that the client's first query
    ///    occurs on QUIC stream 0, the second on 4, and so on (see Section 2.1
    ///    of [RFC9000]).
    ///
    ///    Servers MAY defer processing of a query until the STREAM FIN has been
    ///    indicated on the stream selected by the client.
    ///
    ///    Servers and clients MAY monitor the number of "dangling" streams.
    ///    These are open streams where the following events have not occurred
    ///    after implementation-defined timeouts:
    ///
    ///    *  the expected queries or responses have not been received or,
    ///
    ///    *  the expected queries or responses have been received but not the
    ///       STREAM FIN
    ///
    ///    Implementations MAY impose a limit on the number of such dangling
    ///    streams.  If limits are encountered, implementations MAY close the
    ///    connection.
    ///
    /// 4.2.1.  DNS Message IDs
    ///
    ///    When sending queries over a QUIC connection, the DNS Message ID MUST
    ///    be set to 0.  The stream mapping for DoQ allows for unambiguous
    ///    correlation of queries and responses, so the Message ID field is not
    ///    required.
    ///
    ///    This has implications for proxying DoQ messages to and from other
    ///    transports.  For example, proxies may have to manage the fact that
    ///    DoQ can support a larger number of outstanding queries on a single
    ///    connection than, for example, DNS over TCP, because DoQ is not
    ///    limited by the Message ID space.  This issue already exists for DoH,
    ///    where a Message ID of 0 is recommended.
    ///
    ///    When forwarding a DNS message from DoQ over another transport, a DNS
    ///    Message ID MUST be generated according to the rules of the protocol
    ///    that is in use.  When forwarding a DNS message from another transport
    ///    over DoQ, the Message ID MUST be set to 0.
    /// ```
    fn send_message(&mut self, request: DnsRequest) -> DnsResponseStream {
        if self.is_shutdown {
            panic!("can not send messages after stream is shutdown")
        }

        // The error has the resolver connect again: where the connection is over or soon will be,
        // and where this computer has moved, as the server isn't to follow it from one address to
        // another (section 5.5.4).
        if self.has_idled() || self.quic_connection.close_reason().is_some() || self.has_moved() {
            return NetError::ConnectionClosed.into();
        }

        let send_fut = Self::inner_send(self.quic_connection.clone(), self.heard.clone(), request);

        let Some(request_timeout) = self.request_timeout else {
            return Box::pin(send_fut).into();
        };

        Box::pin(async move {
            timeout(request_timeout, send_fut)
                .await
                .map_err(|_| NetError::Timeout)?
        })
        .into()
    }

    fn shutdown(&mut self) {
        self.is_shutdown = true;
        self.quic_connection
            .close(DoqErrorCode::NoError.into(), b"Shutdown");
    }

    fn is_shutdown(&self) -> bool {
        self.is_shutdown
    }
}

impl Stream for QuicClientStream {
    type Item = Result<(), NetError>;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.is_shutdown {
            Poll::Ready(None)
        } else {
            Poll::Ready(Some(Ok(())))
        }
    }
}

/// A QUIC connection builder for DNS-over-QUIC
#[derive(Clone)]
pub struct QuicClientStreamBuilder {
    crypto_config: Option<rustls::ClientConfig>,
    transport_config: Arc<TransportConfig>,
    bind_addr: Option<SocketAddr>,
    request_timeout: Option<Duration>,
}

impl QuicClientStreamBuilder {
    /// Constructs a new TlsStreamBuilder with the associated ClientConfig
    pub fn crypto_config(mut self, crypto_config: rustls::ClientConfig) -> Self {
        self.crypto_config = Some(crypto_config);
        self
    }

    /// Sets the address to connect from.
    pub fn bind_addr(mut self, bind_addr: SocketAddr) -> Self {
        self.bind_addr = Some(bind_addr);
        self
    }

    /// Set the per-request timeout applied to each DNS send over the QUIC connection.
    ///
    /// When set, each call to [`DnsRequestSender::send_message`] will be cancelled with
    /// [`NetError::Timeout`] if no response arrives within this duration.
    pub fn request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = Some(timeout);
        self
    }

    /// Creates a new QuicStream to the specified name_server
    ///
    /// # Arguments
    ///
    /// * `name_server` - IP and Port for the remote DNS resolver
    /// * `server_name` - The DNS name associated with a certificate
    pub fn build(
        self,
        name_server: SocketAddr,
        server_name: Arc<str>,
    ) -> impl Future<Output = Result<QuicClientStream, NetError>> + Send + 'static {
        self.connect(name_server, server_name)
    }

    /// Creates a new [`DnsExchange`] wrapping the [`QuicClientStream`] from this builder
    pub async fn exchange<P: RuntimeProvider>(
        self,
        socket: Arc<dyn quinn::AsyncUdpSocket>,
        name_server: SocketAddr,
        server_name: Arc<str>,
        provider: P,
    ) -> Result<DnsExchange<P>, NetError> {
        let stream = self
            .connect_with_future(socket, name_server, server_name)
            .await?;
        let (exchange, bg) = DnsExchange::from_stream(stream);
        provider.create_handle().spawn_bg(bg);
        Ok(exchange)
    }

    /// Create a QuicStream with existing connection
    pub fn build_with_future(
        self,
        socket: Arc<dyn quinn::AsyncUdpSocket>,
        name_server: SocketAddr,
        server_name: Arc<str>,
    ) -> impl Future<Output = Result<QuicClientStream, NetError>> + Send + 'static {
        self.connect_with_future(socket, name_server, server_name)
    }

    async fn connect_with_future(
        self,
        socket: Arc<dyn quinn::AsyncUdpSocket>,
        name_server: SocketAddr,
        server_name: Arc<str>,
    ) -> Result<QuicClientStream, NetError> {
        let endpoint_config = quic_config::endpoint();
        let endpoint = Endpoint::new_with_abstract_socket(
            endpoint_config,
            None,
            socket,
            Arc::new(quinn::TokioRuntime),
        )?;
        self.connect_inner(endpoint, name_server, server_name).await
    }

    async fn connect(
        self,
        name_server: SocketAddr,
        server_name: Arc<str>,
    ) -> Result<QuicClientStream, NetError> {
        let connect = if let Some(bind_addr) = self.bind_addr {
            <tokio::net::UdpSocket as UdpSocket>::connect_with_bind(name_server, bind_addr)
        } else {
            <tokio::net::UdpSocket as UdpSocket>::connect(name_server)
        };

        let socket = connect.await?;
        let socket = socket.into_std()?;
        let endpoint_config = quic_config::endpoint();
        let endpoint = Endpoint::new(endpoint_config, None, socket, Arc::new(quinn::TokioRuntime))?;
        self.connect_inner(endpoint, name_server, server_name).await
    }

    async fn connect_inner(
        self,
        endpoint: Endpoint,
        name_server: SocketAddr,
        server_name: Arc<str>,
    ) -> Result<QuicClientStream, NetError> {
        // ensure the ALPN protocol is set correctly
        let mut crypto_config = if let Some(crypto_config) = self.crypto_config {
            crypto_config
        } else {
            client_config().map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("failed to initialize default TLS client config: {e}"),
                )
            })?
        };

        // RFC 9250 section 5.5.3: sessions aren't to be resumed from another address, and the
        // store doesn't say which address one is from. 0-RTT, which needs them, is off unless the
        // caller asked for it.
        if !crypto_config.enable_early_data {
            crypto_config.resumption = Resumption::disabled();
        }

        let connected_from = address_toward(name_server).map(|address| address.ip());
        let server = Server {
            at: name_server,
            name: server_name.clone(),
            from: connected_from,
        };
        if server.is_left_alone() {
            return Err(NetError::from(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "the server didn't answer over QUIC lately",
            )));
        }
        let attempt = Attempt::new(server);
        let connected = connect_quic(
            name_server,
            server_name.clone(),
            quic_stream::DOQ_ALPN,
            crypto_config,
            self.transport_config,
            endpoint,
        )
        .await;
        let quic_connection = match connected {
            Ok(connection) => {
                attempt.succeeded();
                connection
            }
            Err(error) => {
                // What `connect_with_timeout` fails with; the rest never got to the server.
                match error {
                    NetError::Io(_) => attempt.failed(),
                    _ => attempt.never_made(),
                }
                return Err(error);
            }
        };

        Ok(QuicClientStream {
            quic_connection,
            server_name,
            name_server,
            is_shutdown: false,
            request_timeout: self.request_timeout,
            connected_from,
            heard: Arc::new(Mutex::new(Instant::now())),
        })
    }
}

pub(crate) async fn connect_quic(
    addr: SocketAddr,
    server_name: Arc<str>,
    protocol: &[u8],
    mut crypto_config: rustls::ClientConfig,
    transport_config: Arc<TransportConfig>,
    mut endpoint: Endpoint,
) -> Result<Connection, NetError> {
    if crypto_config.alpn_protocols.is_empty() {
        crypto_config.alpn_protocols = vec![protocol.to_vec()];
    }
    let early_data_enabled = crypto_config.enable_early_data;

    let mut client_config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(crypto_config)?));
    client_config.transport_config(transport_config.clone());

    endpoint.set_default_client_config(client_config);

    let connecting = endpoint.connect(addr, &server_name)?;
    // TODO: for Client/Dynamic update, don't use RTT, for queries, do use it.

    Ok(if early_data_enabled {
        match connecting.into_0rtt() {
            Ok((new_connection, _)) => new_connection,
            Err(connecting) => connect_with_timeout(connecting).await?,
        }
    } else {
        connect_with_timeout(connecting).await?
    })
}

async fn connect_with_timeout(connecting: quinn::Connecting) -> Result<Connection, io::Error> {
    match timeout(CONNECT_TIMEOUT, connecting).await {
        Ok(Ok(connection)) => Ok(connection),
        Ok(Err(e)) => Err(e.into()),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("QUIC handshake timed out after {CONNECT_TIMEOUT:?}",),
        )),
    }
}

impl Default for QuicClientStreamBuilder {
    fn default() -> Self {
        let mut transport_config = quic_config::transport();
        // clients never accept new bidirectional streams
        transport_config.max_concurrent_bidi_streams(VarInt::from_u32(0));

        Self {
            crypto_config: None,
            transport_config: Arc::new(transport_config),
            bind_addr: None,
            request_timeout: None,
        }
    }
}
