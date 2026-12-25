use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    time::{Instant, Sleep, sleep},
};

const LINGER_TIME: Duration = Duration::from_millis(500);
const LINGER_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub struct ConnectionState {
    received_part_of_a_request: AtomicBool,
    write_stalled: AtomicBool,
    linger: AtomicBool,
}

impl ConnectionState {
    pub fn request_boundary(&self) {
        self.received_part_of_a_request.store(false, Relaxed);
    }

    pub fn received_part_of_a_request(&self) -> bool {
        self.received_part_of_a_request.load(Relaxed)
    }

    pub fn write_stalled(&self) -> bool {
        self.write_stalled.load(Relaxed)
    }

    pub fn linger_on_close(&self) {
        self.linger.store(true, Relaxed);
    }
}

pub struct ClientStream {
    inner: TcpStream,
    state: Arc<ConnectionState>,
    write_stall: Duration,
    write_timer: Option<Pin<Box<Sleep>>>,
    closing: Option<Closing>,
}

struct Closing {
    timer: Pin<Box<Sleep>>,
    discarded: usize,
}

impl ClientStream {
    pub fn new(inner: TcpStream, state: Arc<ConnectionState>, write_stall: Duration) -> Self {
        Self {
            inner,
            state,
            write_stall,
            write_timer: None,
            closing: None,
        }
    }

    fn watch_write<T>(
        &mut self,
        cx: &mut Context<'_>,
        progress: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if progress.is_ready() {
            self.write_timer = None;
            return progress;
        }
        let limit = self.write_stall;
        let timer = self
            .write_timer
            .get_or_insert_with(|| Box::pin(sleep(limit)));
        ready!(timer.as_mut().poll(cx));
        self.state.write_stalled.store(true, Relaxed);
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }

    fn discard_input(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let closing = self.closing.get_or_insert_with(|| Closing {
            timer: Box::pin(sleep(LINGER_TIME)),
            discarded: 0,
        });
        let mut scratch = [0; 4096];
        while closing.discarded < LINGER_BYTES && closing.timer.deadline() > Instant::now() {
            let mut buffer = ReadBuf::new(&mut scratch);
            match Pin::new(&mut self.inner).poll_read(cx, &mut buffer) {
                Poll::Pending => return closing.timer.as_mut().poll(cx),
                Poll::Ready(Ok(())) if !buffer.filled().is_empty() => {
                    closing.discarded += buffer.filled().len();
                }
                Poll::Ready(_) => break,
            }
        }
        Poll::Ready(())
    }
}

impl AsyncRead for ClientStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        ready!(Pin::new(&mut self.inner).poll_read(cx, buffer))?;
        if buffer.filled().len() > before {
            self.state.received_part_of_a_request.store(true, Relaxed);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for ClientStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let progress = Pin::new(&mut self.inner).poll_write(cx, bytes);
        self.watch_write(cx, progress)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        slices: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let progress = Pin::new(&mut self.inner).poll_write_vectored(cx, slices);
        self.watch_write(cx, progress)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.closing.is_none() {
            ready!(Pin::new(&mut self.inner).poll_shutdown(cx))?;
        }
        if self.state.linger.load(Relaxed) {
            ready!(self.discard_input(cx));
        }
        Poll::Ready(Ok(()))
    }
}
