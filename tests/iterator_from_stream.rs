mod support;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::Stream;
use support::drive_to_completion;

#[test]
fn iterator_yields_all_ready_stream_items() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let executor = RefCell::new(executor);
        let stream = futures::stream::iter([1, 2, 3]);
        let mut iter = stackling_poc::iterator_from_stream(&executor, stream);

        vec![iter.next(), iter.next(), iter.next(), iter.next()]
    }));

    assert_eq!(output, vec![Some(1), Some(2), Some(3), None]);
}

#[test]
fn iterator_waits_for_pending_stream_items() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let executor = RefCell::new(executor);
        let stream = PendingBeforeEachItem::new([10, 20]);
        let mut iter = stackling_poc::iterator_from_stream(&executor, stream);

        vec![iter.next(), iter.next(), iter.next()]
    }));

    assert_eq!(output, vec![Some(10), Some(20), None]);
}

#[test]
fn iterator_accepts_streams_that_borrow_virtual_stack_locals() {
    let output = drive_to_completion(stackling_poc::run(|executor| {
        let values = [4, 5, 6];
        let executor = RefCell::new(executor);
        let stream = futures::stream::iter(values.iter().copied());
        let iter = stackling_poc::iterator_from_stream(&executor, stream);

        iter.collect::<Vec<_>>()
    }));

    assert_eq!(output, vec![4, 5, 6]);
}

#[test]
fn iterator_next_panics_if_executor_is_already_borrowed() {
    let panicked = drive_to_completion(stackling_poc::run(|executor| {
        let executor = RefCell::new(executor);
        let stream = futures::stream::iter([1]);
        let mut iter = stackling_poc::iterator_from_stream(&executor, stream);
        let _borrowed_executor = executor.borrow_mut();

        panic::catch_unwind(AssertUnwindSafe(|| iter.next())).is_err()
    }));

    assert!(panicked);
}

struct PendingBeforeEachItem {
    items: VecDeque<i32>,
    pending: bool,
}

impl PendingBeforeEachItem {
    fn new(items: impl IntoIterator<Item = i32>) -> Self {
        Self {
            items: items.into_iter().collect(),
            pending: false,
        }
    }
}

impl Stream for PendingBeforeEachItem {
    type Item = i32;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.items.is_empty() {
            return Poll::Ready(None);
        }

        if self.pending {
            self.pending = false;
            Poll::Ready(self.items.pop_front())
        } else {
            self.pending = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}
