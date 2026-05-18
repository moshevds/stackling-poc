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

fn clear_events() {
    EVENTS.with(|events| events.borrow_mut().clear());
}

fn push_event(event: &'static str) {
    EVENTS.with(|events| events.borrow_mut().push(event));
}

fn events_snapshot() -> Vec<&'static str> {
    EVENTS.with(|events| events.borrow().clone())
}

fn current_thread_id() -> thread::ThreadId {
    thread::current().id()
}

fn observed_run_thread_ids() -> (thread::ThreadId, thread::ThreadId) {
    drive_to_completion(stackling_poc::run(|executor| {
        let closure_thread = current_thread_id();
        let future_thread = executor.block_on(async { current_thread_id() });

        (closure_thread, future_thread)
    }))
}

fn run_stays_on_current_thread() -> (bool, bool) {
    let polling_thread = current_thread_id();
    let (closure_thread, inner_thread) = observed_run_thread_ids();

    (
        closure_thread == polling_thread,
        inner_thread == polling_thread,
    )
}

fn assert_threads_are(thread_ids: &[thread::ThreadId], expected: thread::ThreadId) {
    assert!(thread_ids.iter().all(|thread| *thread == expected));
}

#[test]
fn run_closure_and_block_on_future_execute_on_the_polling_thread() {
    let polling_thread = current_thread_id();
    let output = observed_run_thread_ids();

    assert_eq!(output, (polling_thread, polling_thread));
}

#[test]
fn thread_local_state_is_shared_across_run_closure_and_block_on_future() {
    clear_events();

    let output = drive_to_completion(stackling_poc::run(|executor| {
        push_event("run");

        let snapshot = executor.block_on(async {
            push_event("future");
            events_snapshot()
        });

        push_event("after");

        snapshot
    }));

    assert_eq!(output, vec!["run", "future"]);
    assert_eq!(events_snapshot(), vec!["run", "future", "after"]);
}

#[test]
fn independent_run_futures_can_be_driven_on_separate_os_threads() {
    let first = thread::spawn(run_stays_on_current_thread);
    let second = thread::spawn(run_stays_on_current_thread);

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
            self.seen.borrow_mut().push(current_thread_id());

            if self.remaining_pending_polls == 0 {
                Poll::Ready(())
            } else {
                self.remaining_pending_polls -= 1;
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        }
    }

    let polling_thread = current_thread_id();
    let observed_threads = Rc::new(RefCell::new(Vec::new()));

    let output = {
        let observed_threads = Rc::clone(&observed_threads);

        drive_to_completion(stackling_poc::run(move |executor| {
            let mut run_threads = vec![current_thread_id()];

            executor.block_on(RecordPollThreads {
                remaining_pending_polls: 2,
                seen: Rc::clone(&observed_threads),
            });

            run_threads.push(current_thread_id());

            executor.block_on(RecordPollThreads {
                remaining_pending_polls: 1,
                seen: Rc::clone(&observed_threads),
            });

            run_threads.push(current_thread_id());
            run_threads
        }))
    };

    assert_threads_are(&output, polling_thread);

    let observed_threads = observed_threads.borrow();
    assert_threads_are(&observed_threads, polling_thread);
}
