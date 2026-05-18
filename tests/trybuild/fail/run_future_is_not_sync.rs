fn assert_sync<T: Sync>(_: T) {}

fn main() {
    let future = stackling_poc::run(|_| 1);

    assert_sync(future);
}
