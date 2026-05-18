fn takes_executor<'stack>(_: &mut stackling_poc::VirtualExecutor<'stack>) {}

fn main() {
    let _ = takes_executor;
}
