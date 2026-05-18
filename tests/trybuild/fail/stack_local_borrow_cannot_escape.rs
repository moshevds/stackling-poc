fn main() {
    let _future = stackling_poc::run(|executor| {
        let value = String::from("stack local");

        executor.block_on(async { &value })
    });
}
