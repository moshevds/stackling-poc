fn main() {
    let token = String::from("move-only");

    let _future = stackling_poc::run(move |_| token);
}
