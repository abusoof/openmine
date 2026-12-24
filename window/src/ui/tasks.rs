//! Work that takes a while, without stopping the window: it runs on a thread of its own, and a
//! task on the window's thread waits for its answer.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

struct Shared<T> {
    value: Option<T>,
    over: bool,
    waiting: Option<Waker>,
}

/// Gives the one answer. Dropped without one, the waiting task hears `None`.
pub struct Answer<T>(Arc<Mutex<Shared<T>>>);

/// The answer, once it is there.
pub struct Later<T>(Arc<Mutex<Shared<T>>>);

fn open<T>(shared: &Mutex<Shared<T>>) -> MutexGuard<'_, Shared<T>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn later<T>() -> (Answer<T>, Later<T>) {
    let shared = Arc::new(Mutex::new(Shared { value: None, over: false, waiting: None }));
    (Answer(shared.clone()), Later(shared))
}

impl<T> Answer<T> {
    pub fn give(self, value: T) {
        open(&self.0).value = Some(value);
    }
}

impl<T> Drop for Answer<T> {
    fn drop(&mut self) {
        let waiting = {
            let mut shared = open(&self.0);
            shared.over = true;
            shared.waiting.take()
        };
        if let Some(waker) = waiting {
            waker.wake();
        }
    }
}

impl<T> Future for Later<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<T>> {
        let mut shared = open(&self.0);
        if shared.over {
            return Poll::Ready(shared.value.take());
        }
        shared.waiting = Some(context.waker().clone());
        Poll::Pending
    }
}

/// Runs a task on the window's thread. It starts at the next turn of the window's loop.
pub fn spawn(task: impl Future<Output = ()> + 'static) {
    // It only fails before the window's loop exists.
    let _ = slint::spawn_local(task);
}

/// Runs `job` on a thread of its own. `None` when the thread could not start.
pub async fn background<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (answer, later) = later();
    std::thread::Builder::new().spawn(move || answer.give(job())).ok()?;
    later.await
}

pub async fn sleep(ms: u64) {
    let (answer, later) = later();
    slint::Timer::single_shot(Duration::from_millis(ms), move || answer.give(()));
    later.await;
}

/// Waits for two answers at once.
pub async fn both<A, B>(first: impl Future<Output = A>, second: impl Future<Output = B>) -> (A, B) {
    let (mut first, mut second) = (std::pin::pin!(first), std::pin::pin!(second));
    let (mut a, mut b) = (None, None);
    std::future::poll_fn(move |context| {
        if a.is_none()
            && let Poll::Ready(value) = first.as_mut().poll(context)
        {
            a = Some(value);
        }
        if b.is_none()
            && let Poll::Ready(value) = second.as_mut().poll(context)
        {
            b = Some(value);
        }
        match (a.take(), b.take()) {
            (Some(x), Some(y)) => Poll::Ready((x, y)),
            (x, y) => {
                (a, b) = (x, y);
                Poll::Pending
            }
        }
    })
    .await
}
