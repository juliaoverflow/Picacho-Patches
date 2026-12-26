use bytes::Bytes;
use std::collections::HashMap;
use std::future;
use std::pin::Pin;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use crate::async_impl::body::ResponseBody;
use crate::async_impl::h3_client::socks::Proxy;
use crate::error::{BoxError, Error, Kind};
use crate::tls::TlsInfo;
use crate::Body;
use bytes::Buf;
use h3::client::SendRequest;
use h3_quinn::{Connection, OpenStreams};
use http::uri::{Authority, Scheme};
use http::{Request, Response, Uri};
use log::{error, trace};

/// The server, and the proxy its connection goes through (patch 0006).
pub(super) type Key = (Scheme, Authority, Option<Proxy>);

#[derive(Clone)]
pub struct Pool {
    inner: Arc<Mutex<PoolInner>>,
}

struct ConnectingLockInner {
    key: Key,
    pool: Arc<Mutex<PoolInner>>,
}

/// A lock that ensures only one HTTP/3 connection is established per host at a
/// time. The lock is automatically released when dropped.
pub struct ConnectingLock(Option<ConnectingLockInner>);

/// A waiter that allows subscribers to receive updates when a new connection is
/// established or when the connection attempt fails. For example, when
/// connection lock is dropped due to an error.
pub struct ConnectingWaiter {
    receiver: watch::Receiver<Option<PoolClient>>,
}

pub enum Connecting {
    /// A connection attempt is already in progress.
    /// You must subscribe to updates instead of initiating a new connection.
    InProgress(ConnectingWaiter),
    /// The connection lock has been acquired, allowing you to initiate a
    /// new connection.
    Acquired(ConnectingLock),
}

impl ConnectingLock {
    fn new(key: Key, pool: Arc<Mutex<PoolInner>>) -> Self {
        Self(Some(ConnectingLockInner { key, pool }))
    }

    /// Picacho patch 0005: hears of the connection this lock is for.
    pub fn waiter(&self) -> ConnectingWaiter {
        // Unwrap is safe as above, and the lock's sender stays until it goes.
        let ConnectingLockInner { key, pool } = self.0.as_ref().unwrap();
        ConnectingWaiter {
            receiver: pool.lock().unwrap().connecting[key].subscribe(),
        }
    }

    /// Forget the lock and return corresponding Key
    fn forget(mut self) -> Key {
        // Unwrap is safe because the Option can be None only after dropping the
        // lock
        self.0.take().unwrap().key
    }
}

impl Drop for ConnectingLock {
    fn drop(&mut self) {
        if let Some(ConnectingLockInner { key, pool }) = self.0.take() {
            let mut pool = pool.lock().unwrap();
            pool.connecting.remove(&key);
            trace!("HTTP/3 connecting lock for {:?} is dropped", key);
        }
    }
}

impl ConnectingWaiter {
    pub async fn receive(mut self) -> Option<PoolClient> {
        match self.receiver.wait_for(Option::is_some).await {
            // unwrap because we already checked that option is Some
            Ok(ok) => Some(ok.as_ref().unwrap().to_owned()),
            Err(_) => None,
        }
    }
}

impl Pool {
    pub fn new(timeout: Option<Duration>, close_idle: bool) -> Self {
        Self {
            inner: Arc::new(Mutex::new(PoolInner {
                connecting: HashMap::new(),
                idle_conns: HashMap::new(),
                timeout,
                close_idle,
            })),
        }
    }

    /// Acquire a connecting lock. This is to ensure that we have only one HTTP3
    /// connection per host.
    pub fn connecting(&self, key: &Key) -> Connecting {
        let mut inner = self.inner.lock().unwrap();

        if let Some(sender) = inner.connecting.get(key) {
            Connecting::InProgress(ConnectingWaiter {
                receiver: sender.subscribe(),
            })
        } else {
            let (tx, _) = watch::channel(None);
            inner.connecting.insert(key.clone(), tx);
            Connecting::Acquired(ConnectingLock::new(key.clone(), Arc::clone(&self.inner)))
        }
    }

    /// Picacho patch 0004: drops `client`'s connection, unless another has
    /// taken its place.
    pub fn forget(&self, key: &Key, client: &PoolClient) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(kept) = inner.idle_conns.get(key) {
            if Arc::ptr_eq(&kept.client.connection, &client.connection) {
                inner.idle_conns.remove(key);
            }
        }
    }

    pub fn try_pool(&self, key: &Key) -> Option<PoolClient> {
        let mut inner = self.inner.lock().unwrap();
        let timeout = inner.timeout;
        if let Some(conn) = inner.idle_conns.get(&key) {
            // We check first if the connection still valid
            // and if not, we remove it from the pool.
            if conn.is_invalid() || (inner.close_idle && conn.slept()) {
                trace!("pooled HTTP/3 connection is invalid so removing it...");
                inner.idle_conns.remove(&key);
                return None;
            }

            if let Some(duration) = timeout {
                if Instant::now().saturating_duration_since(conn.idle_timeout) > duration {
                    trace!("pooled connection expired");
                    inner.idle_conns.remove(&key);
                    return None;
                }
            }
        }

        inner
            .idle_conns
            .get_mut(&key)
            .and_then(|conn| Some(conn.pool()))
    }

    pub fn new_connection(
        &mut self,
        lock: ConnectingLock,
        mut driver: h3::client::Connection<Connection, Bytes>,
        tx: SendRequest<OpenStreams, Bytes>,
        tls_info: Option<TlsInfo>,
    ) -> PoolClient {
        let (close_tx, close_rx) = std::sync::mpsc::channel();
        tokio::spawn(async move {
            let e = future::poll_fn(|cx| driver.poll_close(cx)).await;
            trace!("poll_close returned error {e:?}");
            close_tx.send(e).ok();
        });

        let mut inner = self.inner.lock().unwrap();

        // We clean up "connecting" here so we don't have to acquire the lock again.
        let key = lock.forget();
        let Some(notifier) = inner.connecting.remove(&key) else {
            unreachable!("there should be one connecting lock at a time");
        };
        let client = PoolClient::new(tx, tls_info);

        // Send the client to all our awaiters
        let pool_client = if let Err(watch::error::SendError(Some(unsent_client))) =
            notifier.send(Some(client.clone()))
        {
            // If there are no awaiters, the client is returned to us. As a
            // micro optimisation, let's reuse it and avoid cloning.
            unsent_client
        } else {
            client.clone()
        };

        let conn = PoolConnection::new(pool_client, close_rx);
        if inner.close_idle {
            let pool = Arc::downgrade(&self.inner);
            tokio::spawn(close_idle(
                pool,
                key.clone(),
                Arc::downgrade(&client.connection),
            ));
        }
        inner.insert(key, conn);

        client
    }
}

/// Picacho patch 0005: how long a connection stays without a request.
const IDLE: Duration = Duration::from_secs(30);

/// Drops `connection` from the pool, which closes it, once it had no request
/// for a while: it is kept alive (for answers that take long), so nothing
/// else would end it.
async fn close_idle(pool: Weak<Mutex<PoolInner>>, key: Key, connection: Weak<()>) {
    let mut used = Instant::now();
    loop {
        tokio::time::sleep(IDLE / 3).await;
        let Some(pool) = pool.upgrade() else { return };
        let mut inner = pool.lock().unwrap();
        let Some(kept) = inner.idle_conns.get(&key) else {
            return;
        };
        if !std::ptr::eq(Arc::as_ptr(&kept.client.connection), connection.as_ptr()) {
            return;
        }
        // The pool's own client is the last to know the connection.
        if connection.strong_count() > 1 {
            used = Instant::now();
        } else if used.max(kept.idle_timeout).elapsed() >= IDLE {
            inner.idle_conns.remove(&key);
            return;
        }
    }
}

struct PoolInner {
    connecting: HashMap<Key, watch::Sender<Option<PoolClient>>>,
    idle_conns: HashMap<Key, PoolConnection>,
    timeout: Option<Duration>,
    // Picacho patch 0005: connections kept alive are closed once idle.
    close_idle: bool,
}

impl PoolInner {
    fn insert(&mut self, key: Key, conn: PoolConnection) {
        if self.idle_conns.contains_key(&key) {
            trace!("connection already exists for key {key:?}");
        }

        self.idle_conns.insert(key, conn);
    }
}

#[derive(Clone)]
pub struct PoolClient {
    inner: SendRequest<OpenStreams, Bytes>,
    // Picacho patch 0004: what responses say of their connection.
    tls_info: Option<TlsInfo>,
    // Which connection it is. What is still under way on it holds a client
    // too: h3 closes a connection with its last `SendRequest`, whatever
    // answers are still coming.
    connection: Arc<()>,
}

impl PoolClient {
    pub fn new(tx: SendRequest<OpenStreams, Bytes>, tls_info: Option<TlsInfo>) -> Self {
        Self {
            inner: tx,
            tls_info,
            connection: Arc::default(),
        }
    }

    pub async fn send_request(
        &mut self,
        req: Request<Body>,
    ) -> Result<Response<ResponseBody>, SendError> {
        use hyper::body::Body as _;

        let (head, mut req_body) = req.into_parts();
        let mut req = Request::from_parts(head, ());

        if let Some(n) = req_body.size_hint().exact() {
            if n > 0 {
                req.headers_mut()
                    .insert(http::header::CONTENT_LENGTH, n.into());
            }
        }

        // Picacho patch 0005: it fails only before all of the request's
        // HEADERS frame was written, without which no server acts on it.
        let (mut send, mut recv) = match self.inner.send_request(req).await {
            Ok(stream) => stream.split(),
            Err(e) => {
                return Err(SendError {
                    error: e.into(),
                    unsent: Some(req_body),
                })
            }
        };
        let connection = self.clone();

        let (tx, mut rx) = oneshot::channel::<Result<(), BoxError>>();
        tokio::spawn(async move {
            let _connection = connection;
            let mut req_body = Pin::new(&mut req_body);
            loop {
                match std::future::poll_fn(|cx| req_body.as_mut().poll_frame(cx)).await {
                    Some(Ok(frame)) => {
                        if let Ok(b) = frame.into_data() {
                            if let Err(e) = send.send_data(Bytes::copy_from_slice(&b)).await {
                                if is_stop_sending(&e) {
                                    let _ = tx.send(Ok(()));
                                    return;
                                }
                                if let Err(e) = tx.send(Err(e.into())) {
                                    error!("Failed to communicate send.send_data() error: {e:?}");
                                }
                                return;
                            }
                        }
                    }
                    Some(Err(e)) => {
                        if let Err(e) = tx.send(Err(e.into())) {
                            error!("Failed to communicate req_body read error: {e:?}");
                        }
                        return;
                    }

                    None => break,
                }
            }

            if let Err(e) = send.finish().await {
                if !is_stop_sending(&e) {
                    if let Err(e) = tx.send(Err(e.into())) {
                        error!("Failed to communicate send.finish read error: {e:?}");
                    }
                    return;
                }
            }

            let _ = tx.send(Ok(()));
        });

        tokio::select! {
            Ok(Err(e)) = &mut rx => Err(e.into()),
            resp = recv.recv_response() => {
                let mut resp = resp.map_err(BoxError::from)?;
                if let Some(info) = &self.tls_info {
                    resp.extensions_mut().insert(info.clone());
                }
                let resp_body = crate::async_impl::body::boxed(Incoming::new(recv, resp.headers(), rx, self.clone()));
                Ok(resp.map(|_| resp_body))
            }
        }
    }
}

/// Picacho patch 0005: why a request failed, and its body where the server
/// can't have acted on it.
pub struct SendError {
    pub error: BoxError,
    pub unsent: Option<Body>,
}

impl From<BoxError> for SendError {
    fn from(error: BoxError) -> Self {
        Self {
            error,
            unsent: None,
        }
    }
}

pub struct PoolConnection {
    // This receives errors from polling h3 driver.
    close_rx: Receiver<h3::error::ConnectionError>,
    client: PoolClient,
    idle_timeout: Instant,
    // Picacho patch 0005: when it was made, by both clocks.
    made: (Instant, SystemTime),
}

impl PoolConnection {
    pub fn new(client: PoolClient, close_rx: Receiver<h3::error::ConnectionError>) -> Self {
        Self {
            close_rx,
            client,
            idle_timeout: Instant::now(),
            made: (Instant::now(), SystemTime::now()),
        }
    }

    pub fn pool(&mut self) -> PoolClient {
        self.idle_timeout = Instant::now();
        self.client.clone()
    }

    /// Picacho patch 0005: whether the system slept since the connection was
    /// made, which the server has likely given up on: the wall clock then ran
    /// ahead of the other. Where both count sleep, `close_idle` or QUIC's own
    /// idle timeout ends it on waking.
    fn slept(&self) -> bool {
        let (monotonic, wall) = self.made;
        let wall = wall.elapsed().unwrap_or_default();
        wall.saturating_sub(monotonic.elapsed()) > Duration::from_secs(5)
    }

    pub fn is_invalid(&self) -> bool {
        match self.close_rx.try_recv() {
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => true,
            Ok(_) => true,
        }
    }
}

struct Incoming<S, B> {
    inner: h3::client::RequestStream<S, B>,
    content_length: Option<u64>,
    send_rx: oneshot::Receiver<Result<(), BoxError>>,
    _connection: PoolClient,
}

impl<S, B> Incoming<S, B> {
    fn new(
        stream: h3::client::RequestStream<S, B>,
        headers: &http::header::HeaderMap,
        send_rx: oneshot::Receiver<Result<(), BoxError>>,
        connection: PoolClient,
    ) -> Self {
        Self {
            inner: stream,
            content_length: headers
                .get(http::header::CONTENT_LENGTH)
                .and_then(|h| h.to_str().ok())
                .and_then(|v| v.parse().ok()),
            send_rx,
            _connection: connection,
        }
    }
}

impl<S, B> http_body::Body for Incoming<S, B>
where
    S: h3::quic::RecvStream,
{
    type Data = Bytes;
    type Error = crate::error::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        if let Ok(Err(e)) = self.send_rx.try_recv() {
            return Poll::Ready(Some(Err(crate::error::body(e))));
        }

        match futures_core::ready!(self.inner.poll_recv_data(cx)) {
            Ok(Some(mut b)) => Poll::Ready(Some(Ok(hyper::body::Frame::data(
                b.copy_to_bytes(b.remaining()),
            )))),
            Ok(None) => Poll::Ready(None),
            Err(e) => Poll::Ready(Some(Err(crate::error::body(e)))),
        }
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        if let Some(content_length) = self.content_length {
            hyper::body::SizeHint::with_exact(content_length)
        } else {
            hyper::body::SizeHint::default()
        }
    }
}

pub(super) fn extract_domain(uri: &mut Uri, proxy: Option<Proxy>) -> Result<Key, Error> {
    let uri_clone = uri.clone();
    match (uri_clone.scheme(), uri_clone.authority()) {
        (Some(scheme), Some(auth)) => {
            let scheme_str = scheme.as_str();
            if scheme_str != "https" && scheme_str != "h3" {
                return Err(Error::new(
                    Kind::Request,
                    Some(Box::new(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!(
                            "HTTP/3 only supports 'https' or 'h3' schemes, got: {}",
                            scheme_str
                        ),
                    ))),
                ));
            }
            Ok((scheme.clone(), auth.clone(), proxy))
        }
        _ => Err(Error::new(Kind::Request, None::<Error>)),
    }
}

pub(super) fn domain_as_uri((scheme, auth, _): Key) -> Uri {
    http::uri::Builder::new()
        .scheme(scheme)
        .authority(auth)
        .path_and_query("/")
        .build()
        .expect("domain is valid Uri")
}

/// Picacho patch 0004: whether `error` leaves its connection useless for
/// other requests.
pub(super) fn ends_connection(error: &BoxError) -> bool {
    matches!(
        error.downcast_ref::<h3::error::StreamError>(),
        Some(
            h3::error::StreamError::RemoteClosing { .. }
                | h3::error::StreamError::ConnectionError { .. }
        )
    )
}

/// Picacho patch 0005: whether nothing came from the server for too long.
pub(super) fn went_silent(error: &BoxError) -> bool {
    use h3::error::{ConnectionError, StreamError};
    matches!(
        error.downcast_ref::<StreamError>(),
        Some(StreamError::ConnectionError {
            0: ConnectionError::Timeout { .. },
            ..
        })
    )
}

/// Indicates the remote requested the peer to stop sending data without error.
fn is_stop_sending(e: &h3::error::StreamError) -> bool {
    matches!(
        e,
        h3::error::StreamError::RemoteTerminate {
            code: h3::error::Code::H3_NO_ERROR,
            ..
        }
    )
}
