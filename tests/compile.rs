#[test]
#[ignore]
fn compile_time_api_contract() {
    let tests = trybuild::TestCases::new();
    tests.pass("tests/trybuild/pass/*.rs");
    tests.compile_fail("tests/trybuild/fail/*.rs");
}
