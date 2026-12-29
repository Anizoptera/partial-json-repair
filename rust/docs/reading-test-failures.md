# Reading test failures

Read from `rust/AGENTS.md` "Gate" when a test fails or when a test's expected side is another verb's output.

- **A test failed? Open the line its panic names and read which assertion it is before choosing a fix, and which side (`left` or `right`) is the expected answer.** Several assertions on similar values (two ranges, two counts) fit the same `left`/`right` pair; fixing the one you guessed changes a correct quantity and keeps the real defect. A differential `assert_eq!(whole, streamed)` puts the oracle on the left: read the argument order before designing toward either value.
- **A test whose expected answer is another verb's output (`parse_many(..).count()`) counts what that verb yields: failures are items too.** Name what each item is, count only the claim's items (`filter(Result::is_ok)`), and feed the oracle an input with no value (`""`) to see its count.
