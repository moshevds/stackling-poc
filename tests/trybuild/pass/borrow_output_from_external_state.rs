fn main() {
    let external = String::from("external");

    let _future = stackling_poc::run(|_| external.as_str());
}
