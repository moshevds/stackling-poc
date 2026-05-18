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
