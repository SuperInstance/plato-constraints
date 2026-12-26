# plato-constraints

Constraint assertion engine with built-in and custom checks, dependency resolution, scoring, and batch validation.

## Install

```sh
cargo add plato-constraints
```

## Usage

```rust
use plato_constraints::{
    max_length, Constraint, ConstraintEngine, ConstraintResult, ConstraintSeverity,
    ConstraintStatus,
};

let mut engine = ConstraintEngine::new();

// A built-in check on a field of the context
engine.add(max_length("short", "Title is short", "title", 10));

// A check of your own, registered under the constraint id
engine.add(Constraint::new("c1", "No empty strings"));
engine.register_checker("c1", Box::new(|ctx| {
    let empty = ctx["title"].as_str().is_none_or(str::is_empty);
    let status = if empty { ConstraintStatus::Fail } else { ConstraintStatus::Pass };
    Ok(ConstraintResult::new("c1", status, ConstraintSeverity::Error))
}));

let report = engine.validate(Some(&serde_json::json!({"title": ""})));
assert_eq!((report.passed, report.errors), (1, 1));
```

A constraint with no checker fails. So does one whose dependency is missing, disabled or circular. One whose dependency failed is skipped, so read `errors` together with `skipped`. `timeout_ms` is stored but not enforced.

There is no forbidden-pattern check built in; write one as your own checker.

## Version history

- 0.2.0 (see crates.io): checkers registered under the id are called; built-in checks run; constraints that cannot be checked fail; long dependency chains no longer overflow the stack.
- 0.1.0: first release.

## License

MIT
