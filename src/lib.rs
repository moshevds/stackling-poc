//! Public API stub for the stackling proof of concept.
//!
//! The integration tests in `tests/` define the intended observable behavior.
//! The stack-switching implementation is intentionally left for the next TDD
//! step.

use std::future::Future;
use std::marker::{PhantomData, PhantomPinned};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

pub struct VirtualExecutor<'stack> {
    _stack: PhantomData<&'stack mut ()>,
}

impl<'stack> VirtualExecutor<'stack> {
    pub fn block_on<Fut>(&mut self, _future: Fut) -> Fut::Output
    where
        Fut: Future,
    {
        todo!("VirtualExecutor::block_on is not implemented yet")
    }
}

struct Run<F, R> {
    _f: Option<F>,
    _output: PhantomData<fn() -> R>,
    _not_send: PhantomData<Rc<()>>,
    _not_unpin: PhantomPinned,
}

impl<F, R> Future for Run<F, R>
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    type Output = R;

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let _ = self;
        todo!("stackling_poc::run future is not implemented yet")
    }
}

pub fn run<F, R>(f: F) -> impl Future<Output = R>
where
    F: for<'stack> FnOnce(&'stack mut VirtualExecutor<'stack>) -> R,
{
    Run {
        _f: Some(f),
        _output: PhantomData,
        _not_send: PhantomData,
        _not_unpin: PhantomPinned,
    }
}
