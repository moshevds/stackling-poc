fn assert_send<T: Send>(_: T) {}

fn main() {
    let future = stackling_poc::run(|_| 1);

    assert_send(future);
}
