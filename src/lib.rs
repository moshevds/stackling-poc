use std::alloc::{alloc, dealloc, handle_alloc_error, Layout};
use std::future::Future;
use std::marker::{PhantomData, PhantomPinned};
use std::pin::Pin;
use std::ptr::NonNull;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

const DEFAULT_STACK_SIZE: usize = 64 * 1024;
const STACK_ALIGNMENT: usize = 4096;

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
        let mut cx = Context::from_waker(Waker::noop());

        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => {
                todo!("VirtualExecutor::block_on suspension is not implemented yet")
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

    #[cfg(test)]
    fn size(&self) -> usize {
        self.layout.size()
    }

    #[cfg(test)]
    fn base_addr(&self) -> usize {
        self.base.as_ptr() as usize
    }

    #[cfg(test)]
    fn contains_addr(&self, addr: usize) -> bool {
        let base = self.base_addr();
        (base..=base + self.size()).contains(&addr)
    }

    fn enter<R>(&self, callback: impl FnOnce() -> R) -> R {
        // Safety: `base` and `size` come from the page-aligned allocation held by this value,
        // and the allocation stays alive for the duration of the stack switch.
        unsafe { psm::on_stack(self.base.as_ptr(), self.layout.size(), callback) }
    }
}

impl Drop for StackMemory {
    fn drop(&mut self) {
        unsafe {
            dealloc(self.base.as_ptr(), self.layout);
        }
    }
}

struct Run<F, R> {
    f: Option<F>,
    stack: StackMemory,
    _output: PhantomData<fn() -> R>,
    _not_send: PhantomData<Rc<()>>,
    _not_unpin: PhantomPinned,
}

impl<F, R> Run<F, R>
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    fn new(f: F) -> Self {
        Self {
            f: Some(f),
            stack: StackMemory::allocate(),
            _output: PhantomData,
            _not_send: PhantomData,
            _not_unpin: PhantomPinned,
        }
    }

    fn take_closure(&mut self) -> F {
        self.f
            .take()
            .expect("stackling_poc::run polled after completion")
    }

    fn run_to_completion(&mut self) -> R {
        let f = self.take_closure();
        let stack = &self.stack;

        stack.enter(|| {
            let mut executor = VirtualExecutor::new();
            f(&mut executor)
        })
    }
}

impl<F, R> Future for Run<F, R>
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    type Output = R;

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = unsafe { self.get_unchecked_mut() };
        Poll::Ready(this.run_to_completion())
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
    fn block_on_polls_ready_future_to_completion() {
        let mut executor = VirtualExecutor::new();

        let output = executor.block_on(async { 123 });

        assert_eq!(output, 123);
    }
}
