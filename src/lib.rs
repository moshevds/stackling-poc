use std::alloc::{alloc, dealloc, handle_alloc_error, Layout};
use std::any::Any;
use std::future::Future;
use std::marker::{PhantomData, PhantomPinned};
use std::panic::{self, AssertUnwindSafe};
use std::pin::Pin;
use std::ptr::NonNull;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

const DEFAULT_STACK_SIZE: usize = 64 * 1024;
const STACK_ALIGNMENT: usize = 4096;

fn noop_waker() -> Waker {
    (*Waker::noop()).clone()
}

mod context {
    use std::arch::global_asm;
    use std::cell::Cell;
    use std::ptr::NonNull;
    use std::task::Waker;

    pub(crate) struct Cancelled;

    thread_local! {
        static CURRENT_CONTROL: Cell<*mut FiberControl> = const { Cell::new(std::ptr::null_mut()) };
    }

    pub(crate) struct CurrentControlGuard {
        previous: *mut FiberControl,
    }

    impl Drop for CurrentControlGuard {
        fn drop(&mut self) {
            CURRENT_CONTROL.with(|current| current.set(self.previous));
        }
    }

    pub(crate) fn current_control() -> Option<NonNull<FiberControl>> {
        CURRENT_CONTROL.with(|current| NonNull::new(current.get()))
    }

    pub(crate) fn current_waker() -> Option<Waker> {
        current_control().map(|control| unsafe { control.as_ref().poll_waker().clone() })
    }

    pub(crate) fn set_current_control(control: &mut FiberControl) -> CurrentControlGuard {
        CURRENT_CONTROL.with(|current| {
            let previous = current.replace(control);
            CurrentControlGuard { previous }
        })
    }

    #[cfg(not(target_arch = "x86_64"))]
    compile_error!("stackling_poc currently implements context switching for x86_64 only");

    #[cfg(target_arch = "x86_64")]
    global_asm!(
        r#"
        .text
        .globl stackling_poc_swap_context
        .type stackling_poc_swap_context,@function
    stackling_poc_swap_context:
        mov [rdi], rsp
        mov [rdi + 8], rbx
        mov [rdi + 16], rbp
        mov [rdi + 24], r12
        mov [rdi + 32], r13
        mov [rdi + 40], r14
        mov [rdi + 48], r15

        mov rsp, [rsi]
        mov rbx, [rsi + 8]
        mov rbp, [rsi + 16]
        mov r12, [rsi + 24]
        mov r13, [rsi + 32]
        mov r14, [rsi + 40]
        mov r15, [rsi + 48]
        ret
        .size stackling_poc_swap_context, .-stackling_poc_swap_context

        .globl stackling_poc_start_on_stack
        .type stackling_poc_start_on_stack,@function
    stackling_poc_start_on_stack:
        mov [rdi], rsp
        mov [rdi + 8], rbx
        mov [rdi + 16], rbp
        mov [rdi + 24], r12
        mov [rdi + 32], r13
        mov [rdi + 40], r14
        mov [rdi + 48], r15

        mov r9, rcx
        mov rdi, rsi
        mov rsi, rdx
        mov rdx, r9
        mov rcx, r8
        sub rsp, 8
        call stackling_poc_replace_stack
        ud2
        .size stackling_poc_start_on_stack, .-stackling_poc_start_on_stack
    "#
    );

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RawContext {
        rsp: usize,
        rbx: usize,
        rbp: usize,
        r12: usize,
        r13: usize,
        r14: usize,
        r15: usize,
    }

    impl RawContext {
        const fn empty() -> Self {
            Self {
                rsp: 0,
                rbx: 0,
                rbp: 0,
                r12: 0,
                r13: 0,
                r14: 0,
                r15: 0,
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    unsafe extern "C" {
        fn stackling_poc_swap_context(from: *mut RawContext, to: *const RawContext);

        fn stackling_poc_start_on_stack(
            caller: *mut RawContext,
            base: *mut u8,
            size: usize,
            entry: unsafe extern "C" fn(*mut ()) -> !,
            arg: *mut (),
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[no_mangle]
    unsafe extern "C" fn stackling_poc_replace_stack(
        base: *mut u8,
        size: usize,
        entry: unsafe extern "C" fn(*mut ()) -> !,
        arg: *mut (),
    ) -> ! {
        unsafe {
            psm::replace_stack(base, size, move || entry(arg));
        }
    }

    pub(crate) struct FiberControl {
        caller: RawContext,
        fiber: RawContext,
        poll_waker: Option<Waker>,
        started: bool,
        completed: bool,
        cancelling: bool,
    }

    impl FiberControl {
        pub(crate) fn new() -> Self {
            Self {
                caller: RawContext::empty(),
                fiber: RawContext::empty(),
                poll_waker: None,
                started: false,
                completed: false,
                cancelling: false,
            }
        }

        pub(crate) fn has_started(&self) -> bool {
            self.started
        }

        pub(crate) fn has_completed(&self) -> bool {
            self.completed
        }

        pub(crate) fn has_live_stack(&self) -> bool {
            self.started && !self.completed
        }

        pub(crate) fn mark_completed(&mut self) {
            self.completed = true;
            self.cancelling = false;
        }

        pub(crate) fn request_cancel(&mut self) {
            self.cancelling = true;
        }

        pub(crate) fn is_cancelling(&self) -> bool {
            self.cancelling
        }

        #[cfg(test)]
        pub(crate) fn has_poll_waker(&self) -> bool {
            self.poll_waker.is_some()
        }

        pub(crate) fn set_poll_waker(&mut self, waker: &Waker) {
            self.poll_waker = Some(waker.clone());
        }

        pub(crate) fn clear_poll_waker(&mut self) {
            self.poll_waker = None;
        }

        pub(crate) fn poll_waker(&self) -> &Waker {
            self.poll_waker
                .as_ref()
                .expect("VirtualExecutor::block_on called outside an active poll")
        }

        pub(crate) unsafe fn start_on_stack(
            &mut self,
            base: *mut u8,
            size: usize,
            entry: unsafe extern "C" fn(*mut ()) -> !,
            arg: *mut (),
        ) {
            self.started = true;

            unsafe {
                stackling_poc_start_on_stack(&mut self.caller, base, size, entry, arg);
            }
        }

        pub(crate) unsafe fn suspend(&mut self) {
            unsafe {
                stackling_poc_swap_context(&mut self.fiber, &self.caller);
            }
        }

        pub(crate) unsafe fn resume(&mut self) {
            unsafe {
                stackling_poc_swap_context(&mut self.caller, &self.fiber);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::mem::{offset_of, size_of};

        #[test]
        fn raw_context_layout_matches_assembly_offsets() {
            assert_eq!(offset_of!(RawContext, rsp), 0);
            assert_eq!(offset_of!(RawContext, rbx), 8);
            assert_eq!(offset_of!(RawContext, rbp), 16);
            assert_eq!(offset_of!(RawContext, r12), 24);
            assert_eq!(offset_of!(RawContext, r13), 32);
            assert_eq!(offset_of!(RawContext, r14), 40);
            assert_eq!(offset_of!(RawContext, r15), 48);
            assert_eq!(size_of::<RawContext>(), 56);
        }

        #[test]
        fn fiber_control_live_stack_state_tracks_cancel_and_completion() {
            let mut control = FiberControl::new();
            assert!(!control.has_live_stack());
            assert!(!control.is_cancelling());

            control.started = true;
            assert!(control.has_live_stack());

            control.request_cancel();
            assert!(control.is_cancelling());

            control.mark_completed();
            assert!(!control.has_live_stack());
            assert!(!control.is_cancelling());
        }

        #[test]
        fn current_control_guard_restores_previous_control() {
            let mut first = FiberControl::new();
            let mut second = FiberControl::new();
            let first_ptr = NonNull::from(&mut first);
            let second_ptr = NonNull::from(&mut second);

            assert_eq!(current_control(), None);

            {
                let _first_guard = set_current_control(&mut first);
                assert_eq!(current_control(), Some(first_ptr));

                {
                    let _second_guard = set_current_control(&mut second);
                    assert_eq!(current_control(), Some(second_ptr));
                }

                assert_eq!(current_control(), Some(first_ptr));
            }

            assert_eq!(current_control(), None);
        }

        #[test]
        fn current_waker_clones_active_control_waker() {
            let waker = crate::noop_waker();
            let mut control = FiberControl::new();
            control.set_poll_waker(&waker);

            assert!(current_waker().is_none());

            {
                let _guard = set_current_control(&mut control);
                let current = current_waker().expect("active control missing waker");
                assert!(current.will_wake(&waker));
            }

            assert!(current_waker().is_none());
        }
    }
}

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
        Layout::from_size_align(DEFAULT_STACK_SIZE, STACK_ALIGNMENT)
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

        assert_eq!(stack.size(), DEFAULT_STACK_SIZE);
        assert_eq!(stack.base_addr() % STACK_ALIGNMENT, 0);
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
