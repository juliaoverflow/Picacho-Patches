#![cfg(feature = "http3")]

pub(crate) mod choice;
pub(crate) mod connect;
pub(crate) mod dns;
mod pool;
mod socks;

use crate::async_impl::body::ResponseBody;
use crate::async_impl::h3_client::pool::{Key, Pool, PoolClient};
use crate::error::{BoxError, Error, Kind};
use crate::proxy::Matcher as ProxyMatcher;
use crate::{error, Body};
use connect::H3Connector;
use http::{Request, Response, Uri};
use log::trace;
use socks::Proxy;
use std::future::{self, Future};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use sync_wrapper::SyncWrapper;
use tower::Service;

#[derive(Clone)]
pub(crate) struct H3Client {
    pool: Pool,
    connector: H3Connector,
    proxies: Arc<Vec<ProxyMatcher>>,
    tls_info: bool,
}

/// A proxy without UDP.
struct NotCarried;

impl H3Client {
    pub fn new(
        connector: H3Connector,
        pool_timeout: Option<Duration>,
        proxies: Arc<Vec<ProxyMatcher>>,
        tls_info: bool,
        close_idle: bool,
    ) -> Self {
        H3Client {
            pool: Pool::new(pool_timeout, close_idle),
            connector,
            proxies,
            tls_info,
        }
    }

    async fn get_pooled_client(&mut self, key: Key) -> Result<PoolClient, BoxError> {
        if let Some(client) = self.pool.try_pool(&key) {
            trace!("getting client from pool with key {key:?}");
            return Ok(client);
        }

        trace!("did not find connection {key:?} in pool so connecting...");

        let dest = pool::domain_as_uri(key.clone());
        let proxy = key.2.clone();

        let lock = match self.pool.connecting(&key) {
            pool::Connecting::InProgress(waiter) => {
                trace!("connecting to {key:?} is already in progress, subscribing...");

                match waiter.receive().await {
                    Some(client) => return Ok(client),
                    None => return Err("failed to establish connection for HTTP/3 request".into()),
                }
            }
            pool::Connecting::Acquired(lock) => lock,
        };
        trace!("connecting to {key:?}...");
        let ((driver, tx), info) = self.connector.connect(dest, proxy.as_ref()).await?;
        let info = info.filter(|_| self.tls_info);
        trace!("saving new pooled connection to {key:?}");
        Ok(self.pool.new_connection(lock, driver, tx, info))
    }

    async fn send_request(
        mut self,
        key: Key,
        req: Request<Body>,
    ) -> Result<Response<ResponseBody>, Error> {
        let mut pooled = match self.get_pooled_client(key.clone()).await {
            Ok(client) => client,
            Err(e) => return Err(error::request(e)),
        };
        let result = pooled.send_request(req).await;
        // Picacho patch 0004: no further request goes on a connection that is
        // over or that the server is closing.
        if let Err(e) = &result {
            if pool::ends_connection(&e.error) {
                self.pool.forget(&key, &pooled);
            }
        }
        result.map_err(|e| Error::new(Kind::Request, Some(e.error)))
    }

    /// The proxy a request to `uri` goes through, as over TCP; an error for
    /// one that can't carry QUIC. Going around it would show the server who
    /// asks.
    fn proxy_for(&self, uri: &Uri) -> Result<Option<Proxy>, NotCarried> {
        match self.proxies.iter().find_map(|proxy| proxy.intercept(uri)) {
            Some(proxy) => Proxy::new(&proxy).map(Some).ok_or(NotCarried),
            None => Ok(None),
        }
    }

    pub fn request(&self, mut req: Request<Body>) -> H3ResponseFuture {
        // Picacho patches 0004 and 0006. Asked for each request, as a
        // connection made before may still be open.
        let Ok(proxy) = self.proxy_for(req.uri()) else {
            let error = error::request("the proxy can't carry HTTP/3");
            return H3ResponseFuture {
                inner: SyncWrapper::new(Box::pin(future::ready(Err(error)))),
            };
        };
        let pool_key = match pool::extract_domain(req.uri_mut(), proxy) {
            Ok(s) => s,
            Err(e) => {
                return H3ResponseFuture {
                    inner: SyncWrapper::new(Box::pin(future::ready(Err(e)))),
                }
            }
        };
        H3ResponseFuture {
            inner: SyncWrapper::new(Box::pin(self.clone().send_request(pool_key, req))),
        }
    }
}

impl Service<Request<Body>> for H3Client {
    type Response = Response<ResponseBody>;
    type Error = Error;
    type Future = H3ResponseFuture;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Request<Body>) -> Self::Future {
        self.request(req)
    }
}

pub(crate) struct H3ResponseFuture {
    inner: SyncWrapper<Pin<Box<dyn Future<Output = Result<Response<ResponseBody>, Error>> + Send>>>,
}

impl Future for H3ResponseFuture {
    type Output = Result<Response<ResponseBody>, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.inner.get_mut().as_mut().poll(cx)
    }
}
