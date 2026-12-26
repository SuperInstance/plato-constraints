# Changelog

## 0.2.0

Release date: see crates.io.

### Changed (breaking)
- A constraint that cannot be checked fails. Only a pass scores.
- `Constraint` has a new field, `builtin`.
- Each run starts from empty results.

### Fixed
- A checker registered under the constraint id is called.
- `max_length`, `min_length`, `contains_any` and `confidence_range` run.
- Nothing runs behind a failed or skipped dependency.
- Long dependency chains no longer overflow the stack.
