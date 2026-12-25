//! Work on the engine's runtime, held by whoever wants it done.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// Something under way. Dropping it cancels it, so a page that keeps its load in a field cancels the older by starting
/// a newer. Awaiting it works on any thread, GTK's included.
#[must_use = "dropping it cancels it: keep it, or detach it"]
pub struct Task<T>(Option<JoinHandle<T>>);

impl<T> Task<T> {
    /// Lets it finish by itself.
    pub fn detach(mut self) {
        self.0 = None;
    }

    pub fn is_finished(&self) -> bool {
        self.0.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            t.abort();
        }
    }
}

impl<T> Future for Task<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let Some(task) = self.0.as_mut() else { return Poll::Pending };
        match Pin::new(task).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(t)) => Poll::Ready(t),
            Poll::Ready(Err(e)) => match e.try_into_panic() {
                Ok(panic) => std::panic::resume_unwind(panic),
                // The runtime's shutting down: nobody's left to tell.
                Err(_) => {
                    self.0 = None;
                    Poll::Pending
                }
            },
        }
    }
}

/// Starts work on the engine's runtime, from any thread.
#[derive(Clone)]
pub struct Worker(Handle);

impl Worker {
    pub fn new(runtime: Handle) -> Worker {
        Worker(runtime)
    }

    pub fn spawn<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> Task<T> {
        Task(Some(self.0.spawn(work)))
    }

    /// Begun at once, and finished even if nobody waits for it. None: it was stopped with the engine.
    pub fn to_the_end<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        &self,
        work: F,
    ) -> impl Future<Output = Option<T>> + Send + use<T, F> {
        let (done, out) = tokio::sync::oneshot::channel();
        self.spawn(async move { drop(done.send(work.await)) }).detach();
        async move { out.await.ok() }
    }

    /// For what waits on a disk or a slow sum. It can't be cancelled once it's begun.
    pub fn blocking<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Task<T> {
        Task(Some(self.0.spawn_blocking(work)))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn dropping_a_task_cancels_it_and_detaching_doesnt() {
        let work = Worker::new(Handle::current());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let slow = |n: i32| {
            let tx = tx.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                let _ = tx.send(n);
                n
            }
        };
        drop(work.spawn(slow(1)));
        work.spawn(slow(2)).detach();
        assert_eq!(work.spawn(slow(3)).await, 3);
        drop(tx);
        let mut heard = vec![];
        while let Some(n) = rx.recv().await {
            heard.push(n);
        }
        heard.sort_unstable();
        assert_eq!(heard, [2, 3]);
    }

    #[test]
    fn a_task_is_awaited_outside_the_runtime() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let task = Worker::new(runtime.handle().clone()).spawn(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            7
        });
        // As GTK's loop would: a thread that knows nothing of tokio.
        struct Unpark(std::thread::Thread);
        impl std::task::Wake for Unpark {
            fn wake(self: std::sync::Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = std::sync::Arc::new(Unpark(std::thread::current())).into();
        let mut task = std::pin::pin!(task);
        let got = loop {
            match task.as_mut().poll(&mut Context::from_waker(&waker)) {
                Poll::Ready(n) => break n,
                Poll::Pending => std::thread::park(),
            }
        };
        assert_eq!(got, 7);
    }
}
