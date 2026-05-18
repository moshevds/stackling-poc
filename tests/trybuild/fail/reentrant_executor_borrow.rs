fn main() {
    let _future = stackling_poc::run(|executor| {
        executor.block_on(async {
            executor.block_on(async { 1 })
        })
    });
}
