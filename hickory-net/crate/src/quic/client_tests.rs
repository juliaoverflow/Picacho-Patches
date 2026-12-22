//! The client against a quinn server, which shows what the wire had.

use core::{
    net::{IpAddr, SocketAddr},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use std::{sync::Arc, time::Instant};

use quinn::{
    Connection, ConnectionError, Endpoint, ServerConfig, TransportConfig, VarInt,
    crypto::rustls::QuicServerConfig,
};
use rustls::{
    ClientConfig, NamedGroup, RootCertStore, ServerConfig as TlsServerConfig,
    client::{ClientSessionStore, Resumption, Tls12ClientSessionValue, Tls13ClientSessionValue},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
    version::TLS13,
};

use tokio::time::timeout;

use super::{DoqErrorCode, QuicClientStream, QuicClientStreamBuilder};
use crate::{
    error::NetError,
    proto::{
        op::{DnsRequest, DnsRequestOptions, DnsResponse, Edns, Message, Query},
        rr::{
            Name, RecordType,
            rdata::opt::{EdnsCode, EdnsOption},
        },
    },
    runtime::{RuntimeProvider, TokioRuntimeProvider},
    tls::default_provider,
    xfer::{DnsRequestSender, FirstAnswer},
};

const NAME: &str = "ns.example.com";

/// A server, and what a client needs to trust it.
struct Server {
    endpoint: Endpoint,
    config: ServerConfig,
    trusted: CertificateDer<'static>,
}

impl Server {
    fn new() -> Self {
        Self::speaking(b"doq")
    }

    fn speaking(protocol: &[u8]) -> Self {
        let made = rcgen::generate_simple_self_signed([NAME.to_owned()]).unwrap();
        let trusted = made.cert.der().clone();
        let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
        let mut tls = TlsServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![trusted.clone()], key.into())
            .unwrap();
        tls.alpn_protocols = vec![protocol.to_vec()];
        let crypto = QuicServerConfig::try_from(tls).unwrap();
        let config = ServerConfig::with_crypto(Arc::new(crypto));
        let endpoint =
            Endpoint::server(config.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        Self {
            endpoint,
            config,
            trusted,
        }
    }

    /// How long the connections made from now on may idle.
    fn idle_timeout(&mut self, timeout: Duration) {
        let mut transport = TransportConfig::default();
        transport.max_idle_timeout(Some(timeout.try_into().unwrap()));
        self.config.transport_config(Arc::new(transport));
        self.endpoint.set_server_config(Some(self.config.clone()));
    }

    fn trusting(&self) -> ClientConfig {
        let mut roots = RootCertStore::empty();
        roots.add(self.trusted.clone()).unwrap();
        ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth()
    }

    fn builder(&self) -> QuicClientStreamBuilder {
        QuicClientStream::builder()
            .crypto_config(self.trusting())
            .request_timeout(Duration::from_secs(5))
    }

    /// Connects `builder`'s client, and gives the server's side of the connection too.
    async fn connect(&self, builder: QuicClientStreamBuilder) -> (QuicClientStream, Connection) {
        let client = builder.build(self.endpoint.local_addr().unwrap(), Arc::from(NAME));
        let accept = async { self.endpoint.accept().await.unwrap().await.unwrap() };
        let (client, connection) = tokio::join!(client, accept);
        (client.unwrap(), connection)
    }
}

fn query(name: &str) -> Message {
    let mut message = Message::query();
    message.add_query(Query::query(Name::from_ascii(name).unwrap(), RecordType::A));
    message
}

async fn ask(client: &mut QuicClientStream, message: Message) -> Result<DnsResponse, NetError> {
    let request = DnsRequest::new(message, DnsRequestOptions::default());
    client.send_message(request).first_answer().await
}

/// `message` with its length first.
fn framed(message: &[u8]) -> Vec<u8> {
    let len = u16::try_from(message.len()).unwrap().to_be_bytes();
    [&len[..], message].concat()
}

/// Sends `message`, answers it with what `reply` makes of it, and gives the bytes of the query.
async fn exchange(
    client: &mut QuicClientStream,
    connection: &Connection,
    message: Message,
    reply: impl FnOnce(Message) -> Vec<u8>,
) -> (Result<DnsResponse, NetError>, Vec<u8>) {
    let serve = async {
        let (mut send, mut receive) = connection.accept_bi().await.unwrap();
        let bytes = receive.read_to_end(70_000).await.unwrap();
        let (len, bytes) = bytes.split_first_chunk::<2>().unwrap();
        assert_eq!(usize::from(u16::from_be_bytes(*len)), bytes.len());
        let reply = reply(Message::from_vec(bytes).unwrap());
        send.write_all(&reply).await.unwrap();
        send.finish().unwrap();
        bytes.to_vec()
    };
    tokio::join!(ask(client, message), serve)
}

fn answer(query: Message) -> Vec<u8> {
    framed(&query.into_response().to_vec().unwrap())
}

#[tokio::test]
async fn queries_are_padded() {
    let server = Server::new();
    let (mut client, connection) = server.connect(server.builder()).await;

    let mut with_edns = query("edns.example.com.");
    let mut edns = Edns::new();
    edns.set_max_payload(1232).set_dnssec_ok(true);
    with_edns.edns = Some(edns);

    let label = "a".repeat(60);
    for message in [
        query("a.example.com."),
        query(&format!("{label}.{label}.example.com.")),
        with_edns.clone(),
    ] {
        let (response, sent) = exchange(&mut client, &connection, message.clone(), answer).await;
        response.unwrap();
        assert_eq!(sent.len() % 128, 0, "{}", sent.len());
        let sent = Message::from_vec(&sent).unwrap();
        assert_eq!(sent.metadata.id, 0);
        assert_eq!(sent.queries, message.queries);
        let edns = sent.edns.unwrap();
        assert!(matches!(
            edns.option(EdnsCode::Padding),
            Some(EdnsOption::Unknown(12, zeros)) if zeros.iter().all(|byte| *byte == 0)
        ));
        if let Some(asked) = message.edns {
            assert_eq!(edns.max_payload(), asked.max_payload());
            assert_eq!(edns.flags(), asked.flags());
        }
    }
}

#[tokio::test]
async fn a_padded_query_is_left_as_it_is() {
    let server = Server::new();
    let (mut client, connection) = server.connect(server.builder()).await;

    let mut message = query("a.example.com.");
    let mut edns = Edns::new();
    edns.options_mut()
        .insert(EdnsOption::Unknown(12, vec![0; 5]));
    message.edns = Some(edns);
    message.metadata.id = 0;

    let (response, sent) = exchange(&mut client, &connection, message.clone(), answer).await;
    response.unwrap();
    assert_eq!(sent, message.to_vec().unwrap());
}

/// The code the client closed `connection` with.
async fn closed_with(connection: &Connection) -> VarInt {
    match connection.closed().await {
        ConnectionError::ApplicationClosed(closed) => closed.error_code,
        other => panic!("{other}"),
    }
}

const PROTOCOL_ERROR: VarInt = VarInt::from_u32(2);
const REQUEST_CANCELLED: VarInt = VarInt::from_u32(3);

#[tokio::test]
async fn protocol_errors_close_the_connection() {
    let numbered = |query: Message| {
        let mut reply = query.into_response();
        reply.metadata.id = 7;
        framed(&reply.to_vec().unwrap())
    };
    let cut = |query| {
        let mut reply = answer(query);
        reply.truncate(reply.len() - 3);
        reply
    };
    let none = |_| Vec::new();
    let half_a_length = |_| vec![0];
    let no_header = |_| framed(&[0; 5]);
    let twice = |query: Message| [answer(query.clone()), answer(query)].concat();

    let kept_alive = |query: Message| {
        let mut reply = query.into_response();
        let mut edns = Edns::new();
        edns.options_mut().insert(EdnsOption::Unknown(
            EdnsCode::Keepalive.into(),
            vec![0, 100],
        ));
        reply.edns = Some(edns);
        framed(&reply.to_vec().unwrap())
    };

    let replies: [fn(Message) -> Vec<u8>; 7] = [
        numbered,
        cut,
        none,
        half_a_length,
        no_header,
        twice,
        kept_alive,
    ];
    for (index, reply) in replies.into_iter().enumerate() {
        let server = Server::new();
        let (mut client, connection) = server.connect(server.builder()).await;
        let asked = query("a.example.com.");
        let (response, _) = exchange(&mut client, &connection, asked, reply).await;
        assert!(response.is_err(), "{index}");
        assert_eq!(closed_with(&connection).await, PROTOCOL_ERROR, "{index}");
    }
}

#[tokio::test]
async fn a_response_that_cannot_be_parsed_leaves_the_connection_open() {
    let server = Server::new();
    let (mut client, connection) = server.connect(server.builder()).await;
    // One question announced, and none there.
    let bad = |_| framed(&[0, 0, 0x80, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    let asked = query("a.example.com.");
    let (response, _) = exchange(&mut client, &connection, asked.clone(), bad).await;
    assert!(response.is_err());
    let (response, _) = exchange(&mut client, &connection, asked, answer).await;
    response.unwrap();
    assert!(connection.close_reason().is_none());
}

#[tokio::test]
async fn a_query_given_up_on_is_cancelled() {
    let server = Server::new();
    for abandon in [false, true] {
        let wait = if abandon { 5000 } else { 100 };
        let builder = server
            .builder()
            .request_timeout(Duration::from_millis(wait));
        let (mut client, connection) = server.connect(builder).await;

        let given_up = async {
            let asked = ask(&mut client, query("a.example.com."));
            if abandon {
                assert!(timeout(Duration::from_millis(100), asked).await.is_err());
            } else {
                assert!(matches!(asked.await, Err(NetError::Timeout)));
            }
        };
        let ((), streams) = tokio::join!(given_up, connection.accept_bi());
        let (send, _receive) = streams.unwrap();
        assert_eq!(send.stopped().await.unwrap(), Some(REQUEST_CANCELLED));

        // The connection is still good.
        let asked = query("b.example.com.");
        let (response, _) = exchange(&mut client, &connection, asked, answer).await;
        response.unwrap();
    }
}

#[tokio::test]
async fn an_answered_query_is_not_cancelled() {
    let server = Server::new();
    let (mut client, connection) = server.connect(server.builder()).await;
    let serve = async {
        let (mut send, mut receive) = connection.accept_bi().await.unwrap();
        let bytes = receive.read_to_end(70_000).await.unwrap();
        let reply = answer(Message::from_vec(&bytes[2..]).unwrap());
        // Without a FIN.
        send.write_all(&reply).await.unwrap();
        send.stopped().await.unwrap()
    };
    let (response, stopped) = tokio::join!(ask(&mut client, query("a.example.com.")), serve);
    response.unwrap();
    assert_ne!(stopped, Some(REQUEST_CANCELLED));
    assert!(connection.close_reason().is_none());
}

#[test]
fn unknown_error_codes_are_unspecified_errors() {
    let unspecified = VarInt::from(DoqErrorCode::UnspecifiedError);
    assert_eq!(unspecified, VarInt::from_u32(5));
    for code in [unspecified, VarInt::from_u64(1 << 40).unwrap()] {
        assert!(matches!(
            DoqErrorCode::from(code),
            DoqErrorCode::UnspecifiedError
        ));
    }
}

#[tokio::test]
async fn another_address_ends_the_connection() {
    let server = Server::new();
    let (mut client, connection) = server.connect(server.builder()).await;
    let here = client.connected_from;
    assert_eq!(here, Some(connection.remote_address().ip()));

    client.connected_from = Some(IpAddr::from([192, 0, 2, 1]));
    let moved = ask(&mut client, query("a.example.com.")).await;
    assert!(matches!(moved, Err(NetError::ConnectionClosed)));

    // Not known, or the same.
    for from in [None, here] {
        client.connected_from = from;
        let asked = query("a.example.com.");
        let (response, _) = exchange(&mut client, &connection, asked, answer).await;
        response.unwrap();
    }
}

#[tokio::test]
async fn nothing_is_sent_on_a_connection_that_is_over() {
    let server = Server::new();
    let (mut client, connection) = server.connect(server.builder()).await;
    connection.close(VarInt::from_u32(0), b"");
    server.endpoint.wait_idle().await;
    let asked = ask(&mut client, query("a.example.com.")).await;
    assert!(matches!(asked, Err(NetError::ConnectionClosed)));
}

#[tokio::test]
async fn sockets_are_bound_to_the_address_they_send_from() {
    let provider = TokioRuntimeProvider::new();
    let binder = provider.quic_binder().unwrap();
    let any = SocketAddr::from(([0, 0, 0, 0], 0));
    let server = SocketAddr::from(([127, 0, 0, 1], 853));
    let bound = binder.bind_quic(any, server).unwrap();
    assert_eq!(bound.local_addr().unwrap().ip(), server.ip());
    // The caller's own choice stands.
    let chosen = SocketAddr::from(([127, 0, 0, 2], 0));
    if let Ok(bound) = binder.bind_quic(chosen, server) {
        assert_eq!(bound.local_addr().unwrap().ip(), chosen.ip());
    }
}

/// Counts the sessions a client keeps.
#[derive(Debug, Default)]
struct Sessions(AtomicUsize);

impl ClientSessionStore for Sessions {
    fn set_kx_hint(&self, _: ServerName<'static>, _: NamedGroup) {}
    fn kx_hint(&self, _: &ServerName<'_>) -> Option<NamedGroup> {
        None
    }
    fn set_tls12_session(&self, _: ServerName<'static>, _: Tls12ClientSessionValue) {}
    fn tls12_session(&self, _: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        None
    }
    fn remove_tls12_session(&self, _: &ServerName<'static>) {}
    fn insert_tls13_ticket(&self, _: ServerName<'static>, _: Tls13ClientSessionValue) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn take_tls13_ticket(&self, _: &ServerName<'static>) -> Option<Tls13ClientSessionValue> {
        None
    }
}

#[tokio::test]
async fn sessions_are_kept_only_for_early_data() {
    let server = Server::new();
    for early_data in [false, true] {
        let kept = Arc::new(Sessions::default());
        let mut config = server.trusting();
        config.enable_early_data = early_data;
        config.resumption = Resumption::store(kept.clone());
        let builder = server.builder().crypto_config(config);
        let (mut client, connection) = server.connect(builder).await;
        let asked = query("a.example.com.");
        let (response, _) = exchange(&mut client, &connection, asked, answer).await;
        response.unwrap();
        assert_eq!(kept.0.load(Ordering::Relaxed) > 0, early_data);
    }
}

#[tokio::test]
async fn a_connection_about_to_idle_out_is_not_used() {
    let server = Server::new();
    let (mut client, connection) = server.connect(server.builder()).await;
    let idle_for = |client: &QuicClientStream, seconds| {
        let since = Instant::now().checked_sub(Duration::from_secs(seconds));
        *client.heard.lock().unwrap() = since.unwrap();
    };
    idle_for(&client, 20);
    let asked = query("a.example.com.");
    let (response, _) = exchange(&mut client, &connection, asked.clone(), answer).await;
    response.unwrap();
    // The answer counts.
    assert!(client.heard.lock().unwrap().elapsed() < Duration::from_secs(5));

    idle_for(&client, 25);
    assert!(matches!(
        ask(&mut client, asked).await,
        Err(NetError::ConnectionClosed)
    ));
    assert!(connection.close_reason().is_none());
}

#[tokio::test]
async fn how_long_a_server_waits_is_learned() {
    let mut server = Server::new();
    server.idle_timeout(Duration::from_millis(200));
    let (mut client, connection) = server.connect(server.builder()).await;
    connection.closed().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asked = query("a.example.com.");
    let over = ask(&mut client, asked.clone()).await;
    assert!(matches!(over, Err(NetError::ConnectionClosed)));

    // The next is given up while it's still open.
    server.idle_timeout(Duration::from_secs(20));
    let (mut client, connection) = server.connect(server.builder()).await;
    *client.heard.lock().unwrap() = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
    let over = ask(&mut client, asked).await;
    assert!(matches!(over, Err(NetError::ConnectionClosed)));
    assert!(connection.close_reason().is_none());
}

#[tokio::test]
async fn a_server_without_doq_is_left_alone() {
    let server = Server::speaking(b"h3");
    let at = server.endpoint.local_addr().unwrap();
    let refused = server.builder().build(at, Arc::from(NAME));
    let accept = async { server.endpoint.accept().await.unwrap().await.is_err() };
    let (client, failed) = tokio::join!(refused, accept);
    assert!(client.is_err() && failed);

    // Not even asked.
    let again = server.builder().build(at, Arc::from(NAME)).await;
    assert!(again.err().unwrap().to_string().contains("lately"));
    let asked = timeout(Duration::from_millis(100), server.endpoint.accept()).await;
    assert!(asked.is_err());

    // The same address under another name is another server.
    let other = server.builder().build(at, Arc::from("other.example.com"));
    let accept = async { server.endpoint.accept().await.unwrap().await.is_err() };
    let (client, failed) = tokio::join!(other, accept);
    assert!(client.is_err() && failed);
}
