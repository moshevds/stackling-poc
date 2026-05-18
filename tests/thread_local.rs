mod support;

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};
use std::thread;

use support::drive_to_completion;

thread_local! {
    static EVENTS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

#[test]
#[ignore]
fn run_closure_and_block_on_future_execute_on_the_polling_thread() {
    let polling_thread = thread::current().id();

    let output = drive_to_completion(stackling_poc::run(|executor| {
        let closure_thread = thread::current().id();
        let future_thread = executor.block_on(async { thread::current().id() });

        (closure_thread, future_thread)
    }));

    assert_eq!(output, (polling_thread, polling_thread));
}

#[test]
#[ignore]
fn thread_local_state_is_shared_across_run_closure_and_block_on_future() {
    EVENTS.with(|events| events.borrow_mut().clear());

    let output = drive_to_completion(stackling_poc::run(|executor| {
        EVENTS.with(|events| events.borrow_mut().push("run"));

        let snapshot = executor.block_on(async {
            EVENTS.with(|events| {
                events.borrow_mut().push("future");
                events.borrow().clone()
            })
        });

        EVENTS.with(|events| events.borrow_mut().push("after"));

        snapshot
    }));

    assert_eq!(output, vec!["run", "future"]);
    EVENTS.with(|events| assert_eq!(*events.borrow(), vec!["run", "future", "after"]));
}

#[test]
#[ignore]
fn independent_run_futures_can_be_driven_on_separate_os_threads() {
    let first = thread::spawn(|| {
        let polling_thread = thread::current().id();

        drive_to_completion(stackling_poc::run(move |executor| {
            let closure_thread = thread::current().id();
            let inner_thread = executor.block_on(async { thread::current().id() });

            (
                closure_thread == polling_thread,
                inner_thread == polling_thread,
            )
        }))
    });

    let second = thread::spawn(|| {
        let polling_thread = thread::current().id();

        drive_to_completion(stackling_poc::run(move |executor| {
            let closure_thread = thread::current().id();
            let inner_thread = executor.block_on(async { thread::current().id() });

            (
                closure_thread == polling_thread,
                inner_thread == polling_thread,
            )
        }))
    });

    assert_eq!(first.join().expect("first thread panicked"), (true, true));
    assert_eq!(second.join().expect("second thread panicked"), (true, true));
}

#[test]
#[ignore]
fn all_observable_work_stays_on_polling_thread_across_suspensions() {
    struct RecordPollThreads {
        remaining_pending_polls: usize,
        seen: Rc<RefCell<Vec<thread::ThreadId>>>,
    }

    impl Future for RecordPollThreads {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            self.seen.borrow_mut().push(thread::current().id());

            if self.remaining_pending_polls == 0 {
                Poll::Ready(())
            } else {
                self.remaining_pending_polls -= 1;
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        }
    }

    let polling_thread = thread::current().id();
    let observed_threads = Rc::new(RefCell::new(Vec::new()));

    let output = {
        let observed_threads = Rc::clone(&observed_threads);

        drive_to_completion(stackling_poc::run(move |executor| {
            let mut run_threads = vec![thread::current().id()];

            executor.block_on(RecordPollThreads {
                remaining_pending_polls: 2,
                seen: Rc::clone(&observed_threads),
            });

            run_threads.push(thread::current().id());

            executor.block_on(RecordPollThreads {
                remaining_pending_polls: 1,
                seen: Rc::clone(&observed_threads),
            });

            run_threads.push(thread::current().id());
            run_threads
        }))
    };

    assert!(output.iter().all(|thread| *thread == polling_thread));
    assert!(observed_threads
        .borrow()
        .iter()
        .all(|thread| *thread == polling_thread));
}
