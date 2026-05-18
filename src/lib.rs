use std::alloc::{alloc, dealloc, handle_alloc_error, Layout};
use std::any::Any;
use std::cell::RefCell;
use std::future::Future;
use std::marker::{PhantomData, PhantomPinned};
use std::panic::{self, AssertUnwindSafe};
use std::pin::Pin;
use std::ptr::NonNull;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use futures_core::Stream;

const FALLBACK_STACK_SIZE: usize = 64 * 1024;
const STACK_ALIGNMENT: usize = 4096;

fn noop_waker() -> Waker {
    (*Waker::noop()).clone()
}

fn default_stack_size() -> usize {
    os_default_stack_size().unwrap_or(FALLBACK_STACK_SIZE)
}

#[cfg(unix)]
fn os_default_stack_size() -> Option<usize> {
    let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();

    let result = unsafe { libc::getrlimit(libc::RLIMIT_STACK, limit.as_mut_ptr()) };
    if result != 0 {
        return None;
    }

    let limit = unsafe { limit.assume_init() };
    stack_size_from_rlimit(limit.rlim_cur)
}

#[cfg(not(unix))]
fn os_default_stack_size() -> Option<usize> {
    None
}

#[cfg(unix)]
fn stack_size_from_rlimit(limit: libc::rlim_t) -> Option<usize> {
    if limit == libc::RLIM_INFINITY {
        return None;
    }

    let size = usize::try_from(limit).ok()?;
    stack_size_if_layout_compatible(size)
}

fn stack_size_if_layout_compatible(size: usize) -> Option<usize> {
    (size > 0 && Layout::from_size_align(size, STACK_ALIGNMENT).is_ok()).then_some(size)
}

mod context;

pub struct VirtualExecutor<'stack> {
    _stack: PhantomData<&'stack mut ()>,
}

impl<'stack> VirtualExecutor<'stack> {
    fn new() -> Self {
        Self {
            _stack: PhantomData,
        }
    }

    pub fn block_on<Fut>(&mut self, future: Fut) -> Fut::Output
    where
        Fut: Future,
    {
        let mut future = std::pin::pin!(future);

        loop {
            match Self::poll_once(future.as_mut()) {
                Poll::Ready(output) => return output,
                Poll::Pending => self.suspend_current(),
            }
        }
    }

    fn poll_once<Fut>(mut future: Pin<&mut Fut>) -> Poll<Fut::Output>
    where
        Fut: Future,
    {
        let waker = Self::current_poll_waker();
        let mut cx = Context::from_waker(&waker);

        future.as_mut().poll(&mut cx)
    }

    fn current_poll_waker() -> Waker {
        context::current_waker().unwrap_or_else(noop_waker)
    }

    fn suspend_current(&mut self) {
        match context::current_control() {
            Some(mut control) => unsafe {
                let control = control.as_mut();
                control.suspend();

                if control.is_cancelling() {
                    panic::panic_any(context::Cancelled);
                }
            },
            None => {
                panic!("VirtualExecutor::block_on cannot suspend without stackling_poc::run");
            }
        }
    }
}

pub struct StreamIterator<'executor, 'stack, S> {
    executor: &'executor RefCell<&'stack mut VirtualExecutor<'stack>>,
    stream: Pin<Box<S>>,
}

impl<S> Iterator for StreamIterator<'_, '_, S>
where
    S: Stream,
{
    type Item = S::Item;

    fn next(&mut self) -> Option<Self::Item> {
        let mut executor = self.executor.borrow_mut();
        let mut stream = self.stream.as_mut();

        (*executor).block_on(std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)))
    }
}

/// Converts a [`Stream`] into an [`Iterator`] driven by a virtual executor.
///
/// This is useful when synchronous code running inside [`run`] needs to consume
/// an async stream one item at a time. The executor is normally wrapped at the
/// call site with `let executor = RefCell::new(executor);`.
///
/// # Panics
///
/// The returned iterator's [`Iterator::next`] method panics if the executor
/// [`RefCell`] is already borrowed when `next` is called.
pub fn iterator_from_stream<'executor, 'stack, S>(
    executor: &'executor RefCell<&'stack mut VirtualExecutor<'stack>>,
    stream: S,
) -> StreamIterator<'executor, 'stack, S>
where
    S: Stream,
{
    StreamIterator {
        executor,
        stream: Box::pin(stream),
    }
}

struct StackMemory {
    base: NonNull<u8>,
    layout: Layout,
}

impl StackMemory {
    fn allocate() -> Self {
        let layout = Self::layout();
        let base = unsafe { alloc(layout) };
        let base = match NonNull::new(base) {
            Some(base) => base,
            None => handle_alloc_error(layout),
        };

        Self { base, layout }
    }

    fn layout() -> Layout {
        Layout::from_size_align(default_stack_size(), STACK_ALIGNMENT)
            .expect("stack layout should be valid")
    }

    fn base_ptr(&self) -> *mut u8 {
        self.base.as_ptr()
    }

    fn size(&self) -> usize {
        self.layout.size()
    }

    #[cfg(test)]
    fn base_addr(&self) -> usize {
        self.base_ptr() as usize
    }

    #[cfg(test)]
    fn contains_addr(&self, addr: usize) -> bool {
        let base = self.base_addr();
        (base..base + self.size()).contains(&addr)
    }

    #[cfg(test)]
    fn enter<R>(&self, callback: impl FnOnce() -> R) -> R {
        // Safety: `base` and `size` come from the page-aligned allocation held by this value,
        // and the allocation stays alive for the duration of the stack switch.
        unsafe { psm::on_stack(self.base_ptr(), self.size(), callback) }
    }
}

impl Drop for StackMemory {
    fn drop(&mut self) {
        unsafe {
            dealloc(self.base.as_ptr(), self.layout);
        }
    }
}

// Safety: this type owns a raw allocation and does not expose shared access to stack contents.
unsafe impl Send for StackMemory {}
unsafe impl Sync for StackMemory {}

struct Run<F, R> {
    closure: Option<F>,
    stack: StackMemory,
    control: context::FiberControl,
    output: Option<R>,
    panic_payload: PanicSlot,
    _not_send: PhantomData<Rc<()>>,
    _not_unpin: PhantomPinned,
}

struct PollWakerGuard {
    control: NonNull<context::FiberControl>,
}

impl PollWakerGuard {
    fn set(control: &mut context::FiberControl, waker: &Waker) -> Self {
        control.set_poll_waker(waker);
        Self {
            control: NonNull::from(control),
        }
    }
}

impl Drop for PollWakerGuard {
    fn drop(&mut self) {
        // Safety: guards are only created while the owning `Run` is alive, and `Run` keeps
        // its `FiberControl` in place until this guard has been dropped.
        unsafe {
            self.control.as_mut().clear_poll_waker();
        }
    }
}

type PanicPayload = Box<dyn Any + Send + 'static>;

struct PanicSlot(Option<PanicPayload>);

impl PanicSlot {
    fn empty() -> Self {
        Self(None)
    }

    fn store(&mut self, payload: PanicPayload) {
        self.0 = Some(payload);
    }

    fn take(&mut self) -> Option<PanicPayload> {
        self.0.take()
    }

    fn resume_unwind_if_any(&mut self) {
        if let Some(payload) = self.take() {
            panic::resume_unwind(payload);
        }
    }
}

// Safety: the payload is only accessed through `&mut Run`; `Run` remains intentionally !Sync.
unsafe impl Sync for PanicSlot {}

impl<F, R> Run<F, R>
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    fn new(closure: F) -> Self {
        Self {
            closure: Some(closure),
            stack: StackMemory::allocate(),
            control: context::FiberControl::new(),
            output: None,
            panic_payload: PanicSlot::empty(),
            _not_send: PhantomData,
            _not_unpin: PhantomPinned,
        }
    }

    fn take_closure(&mut self) -> F {
        self.closure
            .take()
            .expect("stackling_poc::run polled after completion")
    }

    fn run_closure(&mut self) -> R {
        let closure = self.take_closure();
        let mut executor = VirtualExecutor::new();

        closure(&mut executor)
    }

    fn poll_run(&mut self, cx: &mut Context<'_>) -> Poll<R> {
        assert!(
            !self.control.has_completed(),
            "stackling_poc::run polled after completion"
        );

        self.poll_stack(cx);
        self.resume_panic_if_needed();

        self.take_completed_output()
            .map_or(Poll::Pending, Poll::Ready)
    }

    fn poll_stack(&mut self, cx: &mut Context<'_>) {
        self.with_poll_waker(cx.waker(), |run| {
            run.with_current_control(|run| run.enter_or_resume_stack())
        });
    }

    fn enter_or_resume_stack(&mut self) {
        if self.control.has_started() {
            unsafe {
                self.control.resume();
            }
        } else {
            let run = self as *mut Self as *mut ();

            unsafe {
                self.control.start_on_stack(
                    self.stack.base_ptr(),
                    self.stack.size(),
                    run_trampoline::<F, R>,
                    run,
                );
            }
        }
    }
}

impl<F, R> Run<F, R> {
    fn with_poll_waker<T>(&mut self, waker: &Waker, callback: impl FnOnce(&mut Self) -> T) -> T {
        let _poll_waker = PollWakerGuard::set(&mut self.control, waker);
        callback(self)
    }

    fn with_current_control<T>(&mut self, callback: impl FnOnce(&mut Self) -> T) -> T {
        let _current = context::set_current_control(&mut self.control);
        callback(self)
    }

    fn finish_from_stack(&mut self, result: Result<R, PanicPayload>) {
        match result {
            Ok(output) => {
                self.output = Some(output);
            }
            Err(payload) if payload.is::<context::Cancelled>() => {}
            Err(payload) => {
                self.panic_payload.store(payload);
            }
        }

        self.control.mark_completed();
    }

    fn take_completed_output(&mut self) -> Option<R> {
        self.control.has_completed().then(|| {
            self.output
                .take()
                .expect("completed stackling_poc::run missing output")
        })
    }

    fn resume_panic_if_needed(&mut self) {
        self.panic_payload.resume_unwind_if_any();
    }

    fn cancel_live_stack(&mut self) {
        self.control.request_cancel();
        self.with_current_control(|run| unsafe {
            run.control.resume();
        });
    }
}

impl<F, R> Drop for Run<F, R> {
    fn drop(&mut self) {
        if self.control.has_live_stack() {
            self.cancel_live_stack();
            self.resume_panic_if_needed();
        }
    }
}

unsafe extern "C" fn run_trampoline<F, R>(run: *mut ()) -> !
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    let run = unsafe { &mut *run.cast::<Run<F, R>>() };

    let result = panic::catch_unwind(AssertUnwindSafe(|| run.run_closure()));
    run.finish_from_stack(result);

    unsafe {
        run.control.suspend();
    }

    std::process::abort();
}

impl<F, R> Future for Run<F, R>
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    type Output = R;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = unsafe { self.get_unchecked_mut() };
        this.poll_run(cx)
    }
}

pub fn run<F, R>(f: F) -> impl Future<Output = R>
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    Run::new(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll};

    fn assert_str_panic_payload(payload: PanicPayload, expected: &'static str) {
        assert_eq!(
            *payload
                .downcast::<&'static str>()
                .expect("wrong panic payload type"),
            expected
        );
    }

    #[test]
    fn stack_memory_allocation_uses_configured_size_and_alignment() {
        let stack = StackMemory::allocate();

        assert_eq!(stack.size(), default_stack_size());
        assert_eq!(stack.base_addr() % STACK_ALIGNMENT, 0);
    }

    #[test]
    fn fallback_stack_size_is_layout_compatible() {
        assert_eq!(
            stack_size_if_layout_compatible(FALLBACK_STACK_SIZE),
            Some(FALLBACK_STACK_SIZE)
        );
    }

    #[test]
    fn zero_stack_size_is_not_layout_compatible() {
        assert_eq!(stack_size_if_layout_compatible(0), None);
    }

    #[cfg(unix)]
    #[test]
    fn finite_rlimit_stack_size_is_used() {
        let limit = (FALLBACK_STACK_SIZE * 2) as libc::rlim_t;

        assert_eq!(stack_size_from_rlimit(limit), Some(FALLBACK_STACK_SIZE * 2));
    }

    #[cfg(unix)]
    #[test]
    fn unlimited_rlimit_stack_size_uses_fallback() {
        assert_eq!(stack_size_from_rlimit(libc::RLIM_INFINITY), None);
    }

    #[cfg(unix)]
    #[test]
    fn default_stack_size_uses_finite_rlimit_stack_when_available() {
        if let Some(os_stack_size) = os_default_stack_size() {
            assert_eq!(default_stack_size(), os_stack_size);
        }
    }

    #[test]
    fn stack_memory_enters_allocated_region() {
        let stack = StackMemory::allocate();

        let stack_pointer = stack.enter(|| psm::stack_pointer() as usize);

        assert!(
            stack.contains_addr(stack_pointer),
            "stack pointer {stack_pointer:#x} outside allocated stack"
        );
    }

    #[test]
    fn stack_memory_contains_only_allocated_address_range() {
        let stack = StackMemory::allocate();
        let base = stack.base_addr();

        assert!(stack.contains_addr(base));
        assert!(stack.contains_addr(base + stack.size() - 1));
        assert!(!stack.contains_addr(base + stack.size()));
    }

    #[test]
    fn panic_slot_stores_and_takes_payload_once() {
        let mut slot = PanicSlot::empty();
        assert!(slot.take().is_none());

        slot.store(Box::new("panic payload"));

        let payload = slot.take().expect("missing panic payload");
        assert_str_panic_payload(payload, "panic payload");
        assert!(slot.take().is_none());
    }

    #[test]
    fn run_resumes_stored_panic_payload_once() {
        let mut run: Run<_, ()> = Run::new(|_| ());
        run.finish_from_stack(Err(Box::new("stored panic") as PanicPayload));

        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            run.resume_panic_if_needed();
        }));

        let payload = result.expect_err("stored panic should resume");
        assert_str_panic_payload(payload, "stored panic");
        assert!(run.panic_payload.take().is_none());
    }

    #[test]
    fn run_finishes_cancelled_stack_without_storing_panic() {
        let mut run: Run<_, ()> = Run::new(|_| ());
        run.finish_from_stack(Err(Box::new(context::Cancelled) as PanicPayload));

        assert!(run.control.has_completed());
        assert!(run.panic_payload.take().is_none());
    }

    #[test]
    fn run_with_poll_waker_clears_poll_waker_during_unwind() {
        let mut run: Run<_, ()> = Run::new(|_| ());
        let waker = noop_waker();

        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            run.with_poll_waker(&waker, |_| panic!("callback panic"));
        }));

        assert!(result.is_err());
        assert!(!run.control.has_poll_waker());
    }

    #[test]
    fn block_on_polls_ready_future_to_completion() {
        let mut executor = VirtualExecutor::new();

        let output = executor.block_on(async { 123 });

        assert_eq!(output, 123);
    }

    #[test]
    #[should_panic(
        expected = "VirtualExecutor::block_on cannot suspend without stackling_poc::run"
    )]
    fn block_on_pending_future_without_run_panics() {
        let mut executor = VirtualExecutor::new();

        executor.block_on(std::future::pending::<()>());
    }

    #[test]
    fn run_poll_clears_poll_waker_after_pending_stack_suspends() {
        let mut future = Box::pin(Run::new(|executor| {
            executor.block_on(std::future::pending::<()>());
        }));
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);

        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));

        let run = unsafe { future.as_mut().get_unchecked_mut() };
        assert!(!run.control.has_poll_waker());
    }
}
