#![allow(dead_code)]

use std::cell::Cell;
use std::future::Future;
use std::marker::PhantomPinned;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
use std::thread;

pub fn drive_to_completion<F>(future: F) -> F::Output
where
    F: Future,
{
    let mut future = Box::pin(future);
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);

    for _ in 0..1_000 {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::yield_now(),
        }
    }

    panic!("future did not complete after 1,000 polls");
}

pub fn noop_waker() -> Waker {
    unsafe fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }

    unsafe fn wake(_: *const ()) {}
    unsafe fn wake_by_ref(_: *const ()) {}
    unsafe fn drop(_: *const ()) {}

    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake_by_ref, drop);

    unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
}

pub fn counting_waker() -> (Waker, Arc<AtomicUsize>) {
    unsafe fn clone(ptr: *const ()) -> RawWaker {
        Arc::<AtomicUsize>::increment_strong_count(ptr.cast::<AtomicUsize>());
        RawWaker::new(ptr, &VTABLE)
    }

    unsafe fn wake(ptr: *const ()) {
        let wakes = Arc::<AtomicUsize>::from_raw(ptr.cast::<AtomicUsize>());
        wakes.fetch_add(1, Ordering::SeqCst);
    }

    unsafe fn wake_by_ref(ptr: *const ()) {
        let wakes = &*ptr.cast::<AtomicUsize>();
        wakes.fetch_add(1, Ordering::SeqCst);
    }

    unsafe fn drop(ptr: *const ()) {
        std::mem::drop(Arc::<AtomicUsize>::from_raw(ptr.cast::<AtomicUsize>()));
    }

    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake_by_ref, drop);

    let wakes = Arc::new(AtomicUsize::new(0));
    let raw = RawWaker::new(Arc::into_raw(Arc::clone(&wakes)).cast::<()>(), &VTABLE);
    let waker = unsafe { Waker::from_raw(raw) };
    (waker, wakes)
}

pub struct DropCounter {
    drops: Rc<Cell<usize>>,
}

impl DropCounter {
    pub fn new(drops: Rc<Cell<usize>>) -> Self {
        Self { drops }
    }
}

impl Drop for DropCounter {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

pub struct PendingOnce<T> {
    output: Option<T>,
    yielded: bool,
}

impl<T> PendingOnce<T> {
    pub fn new(output: T) -> Self {
        Self {
            output: Some(output),
            yielded: false,
        }
    }
}

impl<T> Future for PendingOnce<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();

        if this.yielded {
            Poll::Ready(this.output.take().expect("polled after completion"))
        } else {
            this.yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

impl<T> Unpin for PendingOnce<T> {}

pub struct PendingThenReady<T> {
    remaining_pending_polls: usize,
    output: Option<T>,
}

impl<T> PendingThenReady<T> {
    pub fn new(remaining_pending_polls: usize, output: T) -> Self {
        Self {
            remaining_pending_polls,
            output: Some(output),
        }
    }
}

impl<T> Future for PendingThenReady<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();

        if this.remaining_pending_polls == 0 {
            Poll::Ready(this.output.take().expect("polled after completion"))
        } else {
            this.remaining_pending_polls -= 1;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

impl<T> Unpin for PendingThenReady<T> {}

pub struct NeverReady {
    polled: Rc<Cell<usize>>,
}

impl NeverReady {
    pub fn new(polled: Rc<Cell<usize>>) -> Self {
        Self { polled }
    }
}

impl Future for NeverReady {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.polled.set(self.polled.get() + 1);
        Poll::Pending
    }
}

pub struct NeverReadyWithDrop {
    polled: Rc<Cell<usize>>,
    _drop_guard: DropCounter,
}

impl NeverReadyWithDrop {
    pub fn new(polled: Rc<Cell<usize>>, drops: Rc<Cell<usize>>) -> Self {
        Self {
            polled,
            _drop_guard: DropCounter::new(drops),
        }
    }
}

impl Future for NeverReadyWithDrop {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.polled.set(self.polled.get() + 1);
        Poll::Pending
    }
}

pub struct PendingOnceWithDrop<T> {
    inner: PendingOnce<T>,
    _drop_guard: DropCounter,
}

impl<T> PendingOnceWithDrop<T> {
    pub fn new(output: T, drops: Rc<Cell<usize>>) -> Self {
        Self {
            inner: PendingOnce::new(output),
            _drop_guard: DropCounter::new(drops),
        }
    }
}

impl<T> Future for PendingOnceWithDrop<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        Pin::new(&mut this.inner).poll(cx)
    }
}

impl<T> Unpin for PendingOnceWithDrop<T> {}

pub struct NotUnpinPendingOnce<T> {
    output: Option<T>,
    yielded: bool,
    _pin: PhantomPinned,
}

impl<T> NotUnpinPendingOnce<T> {
    pub fn new(output: T) -> Self {
        Self {
            output: Some(output),
            yielded: false,
            _pin: PhantomPinned,
        }
    }
}

impl<T> Future for NotUnpinPendingOnce<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = unsafe { self.get_unchecked_mut() };

        if this.yielded {
            Poll::Ready(this.output.take().expect("polled after completion"))
        } else {
            this.yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}
