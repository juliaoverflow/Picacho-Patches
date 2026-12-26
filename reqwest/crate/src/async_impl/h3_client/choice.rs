//! Picacho patch 0005: HTTP/3 for requests that didn't ask for it, where the
//! client's owner chooses it, falling back to TCP while nothing was sent.

use super::pool::{self, Connecting, Key, PoolClient};
use super::H3Client;
use crate::async_impl::body::ResponseBody;
use crate::error::{Error, Kind};
use crate::Body;
use http::header::{HeaderMap, HeaderName, CONNECTION, HOST, TRANSFER_ENCODING, UPGRADE};
use http::uri::Scheme;
use http::{Method, Request, Response, Uri, Version};
use log::debug;
use std::sync::Arc;
use std::time::Duration;

/// The most a connection attempt no request waits for may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Chooses which servers' requests go over HTTP/3
/// ([`ClientBuilder::http3_choice`](crate::ClientBuilder::http3_choice)), and
/// hears what there is to choose by. `host` is an IPv6 address without its
/// brackets.
pub trait Http3Choice: Send + Sync + 'static {
    /// Whether requests to `host` and `port` may go over HTTP/3, and how long
    /// one waits for a connection where there is none. One that waited in
    /// vain goes over TCP, while connecting goes on for those after it.
    fn wait(&self, host: &str, port: u16) -> Option<Duration>;
    /// `host` answered an https request over TCP with `headers`, which may
    /// say it has HTTP/3 (`Alt-Svc`).
    fn answered(&self, host: &str, port: u16, headers: &HeaderMap);
    /// An HTTP/3 connection was made.
    fn connected(&self, host: &str, port: u16);
    /// No HTTP/3 connection could be made, or one with a request on it went
    /// silent.
    fn failed(&self, host: &str, port: u16);
}

/// What `HyperService` needs to send some requests over HTTP/3.
#[derive(Clone)]
pub(crate) struct Chooser {
    h3: H3Client,
    choice: Arc<dyn Http3Choice>,
}

fn host_and_port(uri: &Uri) -> Option<(&str, u16)> {
    if uri.scheme() != Some(&Scheme::HTTPS) {
        return None;
    }
    let host = uri.host()?.trim_start_matches('[').trim_end_matches(']');
    Some((host, uri.port_u16().unwrap_or(443)))
}

impl Chooser {
    pub(crate) fn new(h3: H3Client, choice: Arc<dyn Http3Choice>) -> Self {
        Self { h3, choice }
    }

    pub(crate) fn answered(&self, uri: &Uri, headers: &HeaderMap) {
        if let Some((host, port)) = host_and_port(uri) {
            self.choice.answered(host, port, headers);
        }
    }

    /// The answer to `req` over HTTP/3, or `req` as it was, to go over TCP.
    pub(crate) async fn send(
        &self,
        req: Request<Body>,
    ) -> Result<Result<Response<ResponseBody>, Error>, Request<Body>> {
        let Some((host, port)) = host_and_port(req.uri()) else {
            return Err(req);
        };
        // A version asked for is kept to, and a CONNECT is for HTTP/2's own
        // extension.
        if req.version() != Version::HTTP_11 || req.method() == Method::CONNECT {
            return Err(req);
        }
        let Some(wait) = self.choice.wait(host, port) else {
            return Err(req);
        };
        if self.h3.proxied(req.uri()) {
            return Err(req);
        }
        let host = host.to_owned();
        let Ok(key) = pool::extract_domain(&mut req.uri().clone()) else {
            return Err(req);
        };
        let Some(mut client) = self.connection(&key, &host, port, wait).await else {
            return Err(req);
        };
        let (head, body) = req.into_parts();
        let mut over_h3 = Request::from_parts(head.clone(), body);
        *over_h3.version_mut() = Version::HTTP_3;
        // RFC 9114 section 4.2: a connection's own fields aren't sent.
        for name in [
            CONNECTION,
            HOST,
            TRANSFER_ENCODING,
            UPGRADE,
            HeaderName::from_static("keep-alive"),
            HeaderName::from_static("proxy-connection"),
        ] {
            over_h3.headers_mut().remove(name);
        }
        let failed = match client.send_request(over_h3).await {
            Ok(response) => return Ok(Ok(response)),
            Err(failed) => failed,
        };
        if pool::ends_connection(&failed.error) {
            self.h3.pool.forget(&key, &client);
        }
        if pool::went_silent(&failed.error) {
            self.choice.failed(&host, port);
        }
        match failed.unsent {
            Some(body) => {
                debug!("HTTP/3 request not sent, going over TCP: {}", failed.error);
                Err(Request::from_parts(head, body))
            }
            None => Ok(Err(Error::new(Kind::Request, Some(failed.error)))),
        }
    }

    /// The pool's connection, or one made within `wait`. Connecting isn't
    /// given up with the wait.
    async fn connection(
        &self,
        key: &Key,
        host: &str,
        port: u16,
        wait: Duration,
    ) -> Option<PoolClient> {
        if let Some(client) = self.h3.pool.try_pool(key) {
            return Some(client);
        }
        let waiter = match self.h3.pool.connecting(key) {
            Connecting::InProgress(waiter) => waiter,
            Connecting::Acquired(lock) => {
                let waiter = lock.waiter();
                let (mut h3, choice) = (self.h3.clone(), self.choice.clone());
                let (key, host) = (key.clone(), host.to_owned());
                tokio::spawn(async move {
                    let connecting = h3.connector.connect(pool::domain_as_uri(key));
                    match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
                        Ok(Ok(((driver, tx), info))) => {
                            let info = info.filter(|_| h3.tls_info);
                            choice.connected(&host, port);
                            h3.pool.new_connection(lock, driver, tx, info);
                        }
                        Ok(Err(e)) => {
                            debug!("no HTTP/3 connection to {host}: {e}");
                            choice.failed(&host, port);
                        }
                        Err(_) => {
                            debug!("no HTTP/3 connection to {host} in time");
                            choice.failed(&host, port);
                        }
                    }
                });
                waiter
            }
        };
        if wait.is_zero() {
            return None;
        }
        tokio::time::timeout(wait, waiter.receive())
            .await
            .ok()
            .flatten()
    }
}
