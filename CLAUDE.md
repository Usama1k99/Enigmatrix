# Notes for Claude

## Benchmarks

- [docs/BENCHMARKS.md](docs/BENCHMARKS.md) keeps the speed of every version, starting with 3.2.0.
- For a new version, benchmark only that version, as described there, and add its rows to the tables before the release.
  Compare it with the numbers in the file. Don't run the old versions again, unless a result is surprising and has to be
  checked side by side.

## Tests

- Run only the tests and checks that a change needs. A change to the app's looks doesn't need the engine's release checks
  or a benchmark again.
