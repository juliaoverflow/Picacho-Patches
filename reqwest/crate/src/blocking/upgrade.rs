//! Picacho patch 0002: an upgraded connection, read and written blocking.
use std::fmt;
use std::io::{self, Read, Write};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::client::KeepCoreThreadAlive;
use super::wait;
use crate::async_impl;

/// An upgraded HTTP connection (`Response::upgrade`): a WebSocket's, or
/// another protocol's, read and written as a blocking stream. The client's
/// runtime drives it, and is kept running while this is.
pub struct Upgraded {
    inner: async_impl::Upgraded,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
    _thread_handle: KeepCoreThreadAlive,
}

impl Upgraded {
    pub(crate) fn new(inner: async_impl::Upgraded, thread: KeepCoreThreadAlive) -> Self {
        Upgraded {
            inner,
            read_timeout: None,
            write_timeout: None,
            _thread_handle: thread,
        }
    }

    /// How long a read waits for data before it fails with
    /// `ErrorKind::TimedOut` (nothing having been read); `None` waits on.
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) {
        self.read_timeout = timeout;
    }

    /// How long a write or flush waits for room before it fails with
    /// `ErrorKind::TimedOut`; `None` waits on.
    pub fn set_write_timeout(&mut self, timeout: Option<Duration>) {
        self.write_timeout = timeout;
    }
}

fn waited(e: wait::Waited<io::Error>) -> io::Error {
    match e {
        wait::Waited::TimedOut(_) => io::ErrorKind::TimedOut.into(),
        wait::Waited::Inner(e) => e,
    }
}

impl Read for Upgraded {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let inner = &mut self.inner;
        // A read still pending when the time is up has taken nothing.
        let read = futures_util::future::poll_fn(|cx| {
            let mut out = ReadBuf::new(buf);
            match Pin::new(&mut *inner).poll_read(cx, &mut out) {
                Poll::Ready(Ok(())) => Poll::Ready(Ok(out.filled().len())),
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                Poll::Pending => Poll::Pending,
            }
        });
        wait::timeout(read, self.read_timeout).map_err(waited)
    }
}

impl Write for Upgraded {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let inner = &mut self.inner;
        let write = futures_util::future::poll_fn(|cx| Pin::new(&mut *inner).poll_write(cx, buf));
        wait::timeout(write, self.write_timeout).map_err(waited)
    }

    fn flush(&mut self) -> io::Result<()> {
        let inner = &mut self.inner;
        let flush = futures_util::future::poll_fn(|cx| Pin::new(&mut *inner).poll_flush(cx));
        wait::timeout(flush, self.write_timeout).map_err(waited)
    }
}

impl fmt::Debug for Upgraded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Upgraded").finish()
    }
}
