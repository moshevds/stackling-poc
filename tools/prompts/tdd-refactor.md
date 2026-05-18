Do a refactor+cleanup pass.

Focus on:
- sensible internal code structure
- sensible internal unit tests
- no duplication of code where it can be avoided

Constraints:
- Do not un-ignore any additional integration tests in this refactor step.
- Do not weaken, delete, or re-ignore any currently un-ignored integration test.
- Keep all currently un-ignored integration tests passing.
- Run relevant tests/checks before finishing.
- Commit this refactor step before finishing.
- Stage only the files relevant to this step; do not commit `.codex-tdd-loop/` logs or unrelated user changes.
- Use a concise commit message that describes the cleanup.
- If the right refactor step is intentionally a no-op after inspection and verification, create an empty commit with `git commit --allow-empty` so this loop step is still recorded.
- Leave the working tree clean after the commit, except for ignored log files.
