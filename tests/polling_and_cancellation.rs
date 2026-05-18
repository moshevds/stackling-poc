mod support;

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};

use support::{
    counting_waker, noop_waker, NeverReadyWithDrop, NotUnpinPendingOnce, PendingOnce,
    PendingOnceWithDrop, PendingThenReady,
};

#[test]
#[ignore]
fn pending_block_on_future_makes_run_future_pending_then_resumes() {
    let mut future = Box::pin(stackling_poc::run(|executor| {
        executor.block_on(PendingOnce::new("ready"))
    }));

    let (waker, wake_count) = counting_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(wake_count.load(Ordering::SeqCst), 1);
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready("ready"));
}

#[test]
#[ignore]
fn block_on_polls_pending_future_until_it_is_ready_across_outer_polls() {
    let mut future = Box::pin(stackling_poc::run(|executor| {
        executor.block_on(PendingThenReady::new(3, "done"))
    }));

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready("done"));
}

#[test]
#[ignore]
fn block_on_accepts_not_unpin_futures() {
    let mut future = Box::pin(stackling_poc::run(|executor| {
        executor.block_on(NotUnpinPendingOnce::new("done"))
    }));

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready("done"));
}

#[test]
#[ignore]
fn waker_used_by_inner_future_wakes_the_outer_run_future() {
    let mut future = Box::pin(stackling_poc::run(|executor| {
        executor.block_on(PendingOnce::new(()));
        "resumed"
    }));

    let (waker, wake_count) = counting_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(wake_count.load(Ordering::SeqCst), 1);
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready("resumed"));
}

#[test]
#[ignore]
fn inner_future_can_wake_outer_run_future_by_value() {
    struct WakeByValueOnce {
        yielded: bool,
    }

    impl Future for WakeByValueOnce {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if self.yielded {
                Poll::Ready(())
            } else {
                self.yielded = true;
                cx.waker().clone().wake();
                Poll::Pending
            }
        }
    }

    let mut future = Box::pin(stackling_poc::run(|executor| {
        executor.block_on(WakeByValueOnce { yielded: false });
        "resumed"
    }));

    let (waker, wake_count) = counting_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(wake_count.load(Ordering::SeqCst), 1);
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready("resumed"));
}

#[test]
#[ignore]
fn pending_inner_future_uses_latest_outer_waker_after_repoll() {
    struct WakeOnSecondPoll {
        polls: usize,
    }

    impl Future for WakeOnSecondPoll {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            self.polls += 1;
            if self.polls == 2 {
                cx.waker().wake_by_ref();
            }

            Poll::Pending
        }
    }

    let mut future = Box::pin(stackling_poc::run(|executor| {
        executor.block_on(WakeOnSecondPoll { polls: 0 });
    }));

    let (first_waker, first_wakes) = counting_waker();
    let mut first_cx = Context::from_waker(&first_waker);
    assert!(matches!(future.as_mut().poll(&mut first_cx), Poll::Pending));

    let (second_waker, second_wakes) = counting_waker();
    let mut second_cx = Context::from_waker(&second_waker);
    assert!(matches!(
        future.as_mut().poll(&mut second_cx),
        Poll::Pending
    ));

    assert_eq!(first_wakes.load(Ordering::SeqCst), 0);
    assert_eq!(second_wakes.load(Ordering::SeqCst), 1);
}

#[test]
#[ignore]
fn run_closure_is_not_restarted_after_block_on_returns_pending() {
    let calls = Rc::new(Cell::new(0));

    let mut future = Box::pin({
        let calls = Rc::clone(&calls);
        stackling_poc::run(move |executor| {
            calls.set(calls.get() + 1);
            executor.block_on(PendingThenReady::new(2, ()));
            calls.get()
        })
    });

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(calls.get(), 1);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(calls.get(), 1);

    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready(1));
    assert_eq!(calls.get(), 1);
}

#[test]
#[ignore]
fn virtual_stack_state_survives_multiple_pending_block_on_suspensions() {
    let progress = Rc::new(Cell::new(0));

    let mut future = Box::pin({
        let progress = Rc::clone(&progress);
        stackling_poc::run(move |executor| {
            let mut values = vec![10];
            progress.set(1);

            executor.block_on(PendingOnce::new(()));
            values.push(20);
            progress.set(2);

            let value = executor.block_on(PendingOnce::new(30));
            values.push(value);
            progress.set(3);

            values
        })
    });

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(progress.get(), 1);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(progress.get(), 2);

    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready(vec![10, 20, 30]));
    assert_eq!(progress.get(), 3);
}

#[test]
#[ignore]
fn independent_run_futures_can_be_interleaved_on_the_same_thread() {
    let first_progress = Rc::new(Cell::new(0));
    let second_progress = Rc::new(Cell::new(0));

    let mut first = Box::pin({
        let first_progress = Rc::clone(&first_progress);
        stackling_poc::run(move |executor| {
            first_progress.set(1);
            let output = executor.block_on(PendingOnce::new("first"));
            first_progress.set(2);
            output
        })
    });

    let mut second = Box::pin({
        let second_progress = Rc::clone(&second_progress);
        stackling_poc::run(move |executor| {
            second_progress.set(1);
            let output = executor.block_on(PendingOnce::new("second"));
            second_progress.set(2);
            output
        })
    });

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(first.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(first_progress.get(), 1);
    assert_eq!(second_progress.get(), 0);

    assert!(matches!(second.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(first_progress.get(), 1);
    assert_eq!(second_progress.get(), 1);

    assert_eq!(first.as_mut().poll(&mut cx), Poll::Ready("first"));
    assert_eq!(first_progress.get(), 2);
    assert_eq!(second_progress.get(), 1);

    assert_eq!(second.as_mut().poll(&mut cx), Poll::Ready("second"));
    assert_eq!(first_progress.get(), 2);
    assert_eq!(second_progress.get(), 2);
}

#[test]
#[ignore]
fn dropping_run_while_block_on_is_pending_drops_inner_future_and_stack_locals() {
    let inner_polled = Rc::new(Cell::new(0));
    let inner_drops = Rc::new(Cell::new(0));
    let stack_drops = Rc::new(Cell::new(0));

    {
        let mut future = Box::pin({
            let inner_polled = Rc::clone(&inner_polled);
            let inner_drops = Rc::clone(&inner_drops);
            let stack_drops = Rc::clone(&stack_drops);

            stackling_poc::run(move |executor| {
                let _stack_guard = support::DropCounter::new(stack_drops);
                executor.block_on(NeverReadyWithDrop::new(inner_polled, inner_drops));
            })
        });

        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);

        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
        assert_eq!(inner_polled.get(), 1);
    }

    assert_eq!(inner_drops.get(), 1);
    assert_eq!(stack_drops.get(), 1);
}

#[test]
#[ignore]
fn dropping_after_partial_progress_drops_completed_and_pending_inner_futures_once() {
    let completed_inner_drops = Rc::new(Cell::new(0));
    let pending_inner_drops = Rc::new(Cell::new(0));
    let pending_inner_polls = Rc::new(Cell::new(0));
    let stack_drops = Rc::new(Cell::new(0));
    let progress = Rc::new(Cell::new(0));

    {
        let mut future = Box::pin({
            let completed_inner_drops = Rc::clone(&completed_inner_drops);
            let pending_inner_drops = Rc::clone(&pending_inner_drops);
            let pending_inner_polls = Rc::clone(&pending_inner_polls);
            let stack_drops = Rc::clone(&stack_drops);
            let progress = Rc::clone(&progress);

            stackling_poc::run(move |executor| {
                let _stack_guard = support::DropCounter::new(stack_drops);
                progress.set(1);

                executor.block_on(PendingOnceWithDrop::new((), completed_inner_drops));
                progress.set(2);

                executor.block_on(NeverReadyWithDrop::new(
                    pending_inner_polls,
                    pending_inner_drops,
                ));
                progress.set(3);
            })
        });

        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);

        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
        assert_eq!(progress.get(), 1);

        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
        assert_eq!(progress.get(), 2);
        assert_eq!(pending_inner_polls.get(), 1);
    }

    assert_eq!(completed_inner_drops.get(), 1);
    assert_eq!(pending_inner_drops.get(), 1);
    assert_eq!(stack_drops.get(), 1);
    assert_eq!(progress.get(), 2);
}

#[test]
#[ignore]
fn nested_run_with_pending_block_on_resumes_to_completion() {
    let mut future = Box::pin(stackling_poc::run(|outer| {
        let inner = outer.block_on(stackling_poc::run(|inner| {
            let value = inner.block_on(PendingOnce::new(10));
            value + 1
        }));

        inner + 1
    }));

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);

    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready(12));
}

#[test]
#[ignore]
fn dropping_outer_run_while_nested_run_is_pending_drops_both_stacks() {
    let outer_stack_drops = Rc::new(Cell::new(0));
    let inner_stack_drops = Rc::new(Cell::new(0));
    let pending_inner_drops = Rc::new(Cell::new(0));
    let pending_inner_polls = Rc::new(Cell::new(0));

    {
        let mut future = Box::pin({
            let outer_stack_drops = Rc::clone(&outer_stack_drops);
            let inner_stack_drops = Rc::clone(&inner_stack_drops);
            let pending_inner_drops = Rc::clone(&pending_inner_drops);
            let pending_inner_polls = Rc::clone(&pending_inner_polls);

            stackling_poc::run(move |outer| {
                let _outer_guard = support::DropCounter::new(outer_stack_drops);

                outer.block_on(stackling_poc::run(move |inner| {
                    let _inner_guard = support::DropCounter::new(inner_stack_drops);
                    inner.block_on(NeverReadyWithDrop::new(
                        pending_inner_polls,
                        pending_inner_drops,
                    ));
                }));
            })
        });

        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);

        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
    }

    assert_eq!(outer_stack_drops.get(), 1);
    assert_eq!(inner_stack_drops.get(), 1);
    assert_eq!(pending_inner_drops.get(), 1);
    assert_eq!(pending_inner_polls.get(), 1);
}
