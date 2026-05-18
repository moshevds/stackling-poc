fn main() {
    let _future = stackling_poc::run(|executor| {
        let mut value = String::from("outer");

        executor.block_on(async {
            value.push_str(" inner");
        });

        value
    });
}
