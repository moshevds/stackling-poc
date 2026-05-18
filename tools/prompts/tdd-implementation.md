Choose exactly one currently ignored integration test that makes the most sense as the next TDD step, un-ignore only that test, and create the implementation that allows that test to pass.

Follow TDD discipline:
- Pick the next ignored integration test yourself based on the smallest sensible step toward the public API contract.
- Remove `#[ignore]` from exactly one integration test for this implementation step.
- Implement real behavior for that test; do not fake the result in the test or weaken the test.
- This crate is a stackful async proof of concept. The real implementation must use the `psm` crate for stack management.
- Keep all previously un-ignored integration tests passing.
- Run the selected test and any relevant checks before finishing.
- Do not re-ignore a test that has been un-ignored.
- Commit this implementation step before finishing.
- Stage only the files relevant to this step; do not commit `.codex-tdd-loop/` logs or unrelated user changes.
- Use a concise commit message that names the newly un-ignored test or behavior.
- Leave the working tree clean after the commit, except for ignored log files.
