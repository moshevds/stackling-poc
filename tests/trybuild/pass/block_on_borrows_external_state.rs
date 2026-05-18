fn main() {
    let external = String::from("external");

    let _future = stackling_poc::run(|executor| {
        executor.block_on(async { external.as_str() })
    });
}
