fn assert_unpin<T: Unpin>(_: T) {}

fn main() {
    let future = stackling_poc::run(|_| 1);

    assert_unpin(future);
}
