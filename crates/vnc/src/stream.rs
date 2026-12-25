//! Lets the VNC library have streams and futures that only one thread uses at a time.

use std::io::Result;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The library asks for `Sync`, though it never shares them. A lock that is never taken gives it.
pub struct Alone<T>(Mutex<T>);

impl<T: Unpin> Alone<T> {
    pub fn new(inner: T) -> Alone<T> {
        Alone(Mutex::new(inner))
    }

    fn inner(self: Pin<&mut Self>) -> Pin<&mut T> {
        let inner = self.get_mut().0.get_mut();
        Pin::new(inner.unwrap_or_else(PoisonError::into_inner))
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Alone<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        self.inner().poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Alone<T> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<Result<usize>> {
        self.inner().poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        self.inner().poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        self.inner().poll_shutdown(cx)
    }
}

impl<T: Future + Unpin> Future for Alone<T> {
    type Output = T::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T::Output> {
        self.inner().poll(cx)
    }
}
