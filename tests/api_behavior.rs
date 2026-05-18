mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use support::drive_to_completion;

struct DropEvent {
    events: Rc<RefCell<Vec<&'static str>>>,
    name: &'static str,
}

impl DropEvent {
    fn new(events: Rc<RefCell<Vec<&'static str>>>, name: &'static str) -> Self {
        Self { events, name }
    }
}

impl Drop for DropEvent {
    fn drop(&mut self) {
        self.events.borrow_mut().push(self.name);
    }
}

#[test]
fn run_future_returns_function_output() {
    let output = drive_to_completion(stackling_poc::run(|_| 42));

    assert_eq!(output, 42);
}

#[test]
#[ignore]
fn run_closure_is_lazy_until_the_future_is_polled() {
    let called = Rc::new(Cell::new(false));

    let future = {
        let called = Rc::clone(&called);
        stackling_poc::run(move |_| {
            called.set(true);
            "finished"
        })
    };

    assert!(!called.get());

    let output = drive_to_completion(future);

    assert!(called.get());
    assert_eq!(output, "finished");
}

#[test]
#[ignore]
fn dropping_run_future_before_poll_drops_captures_without_running_closure() {
    let called = Rc::new(Cell::new(false));
    let capture_drops = Rc::new(Cell::new(0));

    let future = {
        let called = Rc::clone(&called);
        let guard = support::DropCounter::new(Rc::clone(&capture_drops));
        stackling_poc::run(move |_| {
            let _guard = guard;
            called.set(true);
        })
    };

    drop(future);

    assert!(!called.get());
    assert_eq!(capture_drops.get(), 1);
}

#[test]
#[ignore]
fn run_accepts_fn_once_and_invokes_it_exactly_once() {
    let calls = Rc::new(Cell::new(0));
    let token = String::from("move-only input");

    let output = {
        let calls = Rc::clone(&calls);
        drive_to_completion(stackling_poc::run(move |_| {
            calls.set(calls.get() + 1);
            token
        }))
    };

    assert_eq!(output, "move-only input");
    assert_eq!(calls.get(), 1);
}

#[test]
fn block_on_ready_future_returns_its_output() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        executor.block_on(async { 123 })
    }));

    assert_eq!(output, 123);
}

#[test]
#[ignore]
fn sequential_block_on_calls_resume_the_same_stack_state() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let mut values = Vec::new();

        values.push(executor.block_on(async { 1 }));
        values.push(executor.block_on(async { 2 }));
        values.push(executor.block_on(async { 3 }));

        values
    }));

    assert_eq!(output, vec![1, 2, 3]);
}

#[test]
#[ignore]
fn block_on_allows_futures_that_borrow_virtual_stack_locals() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let mut text = String::from("outer");

        let inner_len = executor.block_on(async {
            text.push_str(" + inner");
            text.len()
        });

        text.push_str(" + after");
        (text, inner_len)
    }));

    assert_eq!(output, (String::from("outer + inner + after"), 13));
}

#[test]
#[ignore]
fn block_on_does_not_require_send_or_static_futures() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let value = Rc::new(RefCell::new(10));
        let returned = executor.block_on({
            let value = Rc::clone(&value);
            async move {
                *value.borrow_mut() += 5;
                value
            }
        });

        let result = *returned.borrow();
        result
    }));

    assert_eq!(output, 15);
}

#[test]
#[ignore]
fn nested_run_future_can_be_driven_by_block_on() {
    let output = drive_to_completion(stackling_poc::run(|outer| {
        let inner = outer.block_on(stackling_poc::run(|inner| {
            let value = inner.block_on(async { 5 });
            value + 1
        }));

        inner + 1
    }));

    assert_eq!(output, 7);
}

#[test]
#[ignore]
fn captures_stack_locals_inner_futures_and_outputs_drop_exactly_once_on_success() {
    let capture_drops = Rc::new(Cell::new(0));
    let stack_drops = Rc::new(Cell::new(0));
    let inner_drops = Rc::new(Cell::new(0));
    let output_drops = Rc::new(Cell::new(0));

    let output = {
        let capture_guard = support::DropCounter::new(Rc::clone(&capture_drops));
        let stack_drops = Rc::clone(&stack_drops);
        let inner_drops = Rc::clone(&inner_drops);
        let output_drops = Rc::clone(&output_drops);

        drive_to_completion(stackling_poc::run(move |executor| {
            let _capture_guard = capture_guard;
            let _stack_guard = support::DropCounter::new(stack_drops);

            executor.block_on(async {
                let _inner_guard = support::DropCounter::new(inner_drops);
                17
            });

            support::DropCounter::new(output_drops)
        }))
    };

    assert_eq!(capture_drops.get(), 1);
    assert_eq!(stack_drops.get(), 1);
    assert_eq!(inner_drops.get(), 1);
    assert_eq!(output_drops.get(), 0);

    drop(output);

    assert_eq!(output_drops.get(), 1);
}

#[test]
#[ignore]
fn completed_inner_future_is_dropped_before_block_on_returns_to_closure() {
    struct ReadyWithDrop {
        drops: Rc<Cell<usize>>,
    }

    impl std::future::Future for ReadyWithDrop {
        type Output = ();

        fn poll(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Self::Output> {
            std::task::Poll::Ready(())
        }
    }

    impl Drop for ReadyWithDrop {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }

    let inner_drops = Rc::new(Cell::new(0));

    let drops_seen_after_block_on = {
        let inner_drops = Rc::clone(&inner_drops);
        drive_to_completion(stackling_poc::run(move |executor| {
            executor.block_on(ReadyWithDrop {
                drops: Rc::clone(&inner_drops),
            });

            inner_drops.get()
        }))
    };

    assert_eq!(drops_seen_after_block_on, 1);
    assert_eq!(inner_drops.get(), 1);
}

#[test]
#[ignore]
fn successful_run_preserves_normal_drop_order_for_stack_locals_and_output() {
    let events = Rc::new(RefCell::new(Vec::new()));

    let output = {
        let events = Rc::clone(&events);

        drive_to_completion(stackling_poc::run(move |executor| {
            let _first = DropEvent::new(Rc::clone(&events), "first stack local");
            let _second = DropEvent::new(Rc::clone(&events), "second stack local");

            executor.block_on(async {});

            DropEvent::new(Rc::clone(&events), "output")
        }))
    };

    assert_eq!(
        *events.borrow(),
        vec!["second stack local", "first stack local"]
    );

    drop(output);

    assert_eq!(
        *events.borrow(),
        vec!["second stack local", "first stack local", "output"]
    );
}
