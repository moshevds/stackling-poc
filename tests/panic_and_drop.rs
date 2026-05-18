mod support;

use std::cell::Cell;
use std::future::Future;
use std::panic::{self, AssertUnwindSafe};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use support::drive_to_completion;

#[derive(Debug, PartialEq)]
struct PanicMarker(&'static str);

struct PanicOnPoll {
    marker: &'static str,
}

impl Future for PanicOnPoll {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        panic::panic_any(PanicMarker(self.marker));
    }
}

#[test]
#[ignore]
fn panic_from_run_closure_propagates_original_payload() {
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        drive_to_completion(stackling_poc::run(|_| -> usize {
            panic::panic_any(PanicMarker("closure panic"));
        }))
    }));

    let payload = result.expect_err("run future should panic");
    assert_eq!(
        *payload
            .downcast::<PanicMarker>()
            .expect("wrong panic payload"),
        PanicMarker("closure panic")
    );
}

#[test]
#[ignore]
fn panic_from_block_on_future_propagates_original_payload() {
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        drive_to_completion(stackling_poc::run(|executor| {
            executor.block_on(PanicOnPoll {
                marker: "inner future panic",
            });
        }))
    }));

    let payload = result.expect_err("run future should panic");
    assert_eq!(
        *payload
            .downcast::<PanicMarker>()
            .expect("wrong panic payload"),
        PanicMarker("inner future panic")
    );
}

#[test]
#[ignore]
fn panic_from_block_on_future_can_be_caught_inside_the_run_closure() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            executor.block_on(PanicOnPoll {
                marker: "caught inner panic",
            });
        }));

        assert!(result.is_err());
        99
    }));

    assert_eq!(output, 99);
}

#[test]
#[ignore]
fn stack_locals_are_dropped_when_run_closure_panics() {
    let stack_drops = Rc::new(Cell::new(0));

    let result = {
        let stack_drops = Rc::clone(&stack_drops);
        panic::catch_unwind(AssertUnwindSafe(|| {
            drive_to_completion(stackling_poc::run(move |_| -> () {
                let _guard = support::DropCounter::new(stack_drops);
                panic::panic_any(PanicMarker("drop stack local"));
            }))
        }))
    };

    assert!(result.is_err());
    assert_eq!(stack_drops.get(), 1);
}

#[test]
#[ignore]
fn stack_locals_and_inner_future_are_dropped_when_block_on_future_panics() {
    struct PanickingFuture {
        _drop_guard: support::DropCounter,
    }

    impl Future for PanickingFuture {
        type Output = ();

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            panic::panic_any(PanicMarker("panic while dropping"));
        }
    }

    let inner_drops = Rc::new(Cell::new(0));
    let stack_drops = Rc::new(Cell::new(0));

    let result = {
        let inner_drops = Rc::clone(&inner_drops);
        let stack_drops = Rc::clone(&stack_drops);
        panic::catch_unwind(AssertUnwindSafe(|| {
            drive_to_completion(stackling_poc::run(move |executor| {
                let _stack_guard = support::DropCounter::new(stack_drops);
                executor.block_on(PanickingFuture {
                    _drop_guard: support::DropCounter::new(inner_drops),
                });
            }))
        }))
    };

    assert!(result.is_err());
    assert_eq!(inner_drops.get(), 1);
    assert_eq!(stack_drops.get(), 1);
}

#[test]
#[ignore]
fn executor_can_be_reused_after_catching_block_on_panic() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            executor.block_on(PanicOnPoll {
                marker: "caught direct panic",
            });
        }));

        assert!(result.is_err());

        executor.block_on(async { 123 })
    }));

    assert_eq!(output, 123);
}

#[test]
#[ignore]
fn stack_locals_are_dropped_when_run_closure_panics_after_suspension() {
    let progress = Rc::new(Cell::new(0));
    let stack_drops = Rc::new(Cell::new(0));

    let result = {
        let progress = Rc::clone(&progress);
        let stack_drops = Rc::clone(&stack_drops);

        panic::catch_unwind(AssertUnwindSafe(|| {
            let progress_for_closure = Rc::clone(&progress);
            let stack_drops_for_closure = Rc::clone(&stack_drops);

            let mut future = Box::pin(stackling_poc::run(move |executor| -> () {
                let _guard = support::DropCounter::new(stack_drops_for_closure);
                progress_for_closure.set(1);

                executor.block_on(support::PendingOnce::new(()));

                progress_for_closure.set(2);
                panic::panic_any(PanicMarker("panic after suspension"));
            }));

            let waker = support::noop_waker();
            let mut cx = Context::from_waker(&waker);

            assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));
            assert_eq!(progress.get(), 1);

            let _ = future.as_mut().poll(&mut cx);
        }))
    };

    let payload = result.expect_err("run future should panic after suspension");
    assert_eq!(
        *payload
            .downcast::<PanicMarker>()
            .expect("wrong panic payload"),
        PanicMarker("panic after suspension")
    );
    assert_eq!(progress.get(), 2);
    assert_eq!(stack_drops.get(), 1);
}

#[test]
#[ignore]
fn panic_from_nested_run_propagates_original_payload() {
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        drive_to_completion(stackling_poc::run(|outer| {
            outer.block_on(stackling_poc::run(|inner| {
                inner.block_on(async {
                    panic::panic_any(PanicMarker("nested panic"));
                });
            }));
        }))
    }));

    let payload = result.expect_err("nested run should panic");
    assert_eq!(
        *payload
            .downcast::<PanicMarker>()
            .expect("wrong panic payload"),
        PanicMarker("nested panic")
    );
}

#[test]
#[ignore]
fn catching_nested_run_panic_inside_outer_run_can_continue() {
    let output = drive_to_completion(stackling_poc::run(|outer| {
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            outer.block_on(stackling_poc::run(|inner| {
                inner.block_on(PanicOnPoll {
                    marker: "caught nested panic",
                });
            }));
        }));

        assert!(result.is_err());
        outer.block_on(async { 44 })
    }));

    assert_eq!(output, 44);
}
