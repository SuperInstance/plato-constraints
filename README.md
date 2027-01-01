# plato-constraints

A constraint assertion engine over JSON contexts: named constraints with
severities, weights, and dependencies, checked by built-in field checks
or caller-registered checker functions, evaluated in dependency order,
and summarised as a weighted score. A constraint that cannot be checked
— no checker, missing/disabled/circular dependency — **fails**; it is
never silently passed.

```toml
[dependencies]
plato-constraints = "0.2.1"
```

## Why it exists

Which assertions about a structured document hold, in what order must
they be evaluated when assertions depend on each other, and what is the
aggregate verdict? The crate owns ordering, dependency failure
propagation, and scoring; the caller owns what the assertions mean. The
negative space: there is **no forbidden-pattern check built in** (the
crate description once implied one; write it as a checker), no schema
language, no sandboxing of checkers (they are Rust closures running
in-process), and `timeout_ms` is stored but **not enforced** — a checker
that hangs hangs validation. For pattern-list gating of action strings
use [plato-deadband](https://github.com/SuperInstance/plato-deadband);
for tile-specific gates use
[plato-tile-validate](https://github.com/SuperInstance/plato-tile-validate).

## Theory

A `Constraint` has an `id`, `name`, severity (`Error`/`Warning`/`Info`),
`depends_on` ids, `enabled`, `tags`, `weight`, retry fields, and either
a `Builtin` check or a checker registered under its `check_fn` name (or
its id). Built-ins inspect one field of the JSON context:
`max_length`, `min_length`, `contains_any`, `confidence_range`.

**Evaluation.** `validate(context)` topologically orders enabled
constraints by dependency (iteratively; long chains do not overflow the
stack) and evaluates each:

- If any dependency **failed or was skipped**, the constraint is
  `Skip` — read `errors` together with `skipped`, because a skipped
  error-severity constraint is not counted in `errors`.
- If any dependency is missing, disabled, circular, or unfinished, the
  constraint **fails** with that message.
- Otherwise its checker runs. A checker returning `Err` is retried up
  to `max_retries` times (clamped to 10, sleeping 100 ms × attempt
  between tries — validation can therefore block for seconds on a
  persistently erroring checker). A checker returning `Ok(result)`
  decides status/message/score/details; severity in the report is the
  constraint's, not the result's.
- No checker and no built-in: fail, "No checker registered".

**Scoring.** Each passing constraint contributes its score (clamped to
$\[0,1]$; non-finite becomes 0); failing/skipped contribute 0. Report
score is the weight-weighted mean over enabled constraints with finite
positive weight — a constraint with weight 0 or NaN is checked and
counted but does not move the score. `fail_fast` stops after the first
error-severity failure; unreached constraints count as skipped.

**Cycles.** `check_circular_deps()` returns the cycles found;
`topological_order()` still returns an order (cycle members evaluate
and fail on their unfinished dependencies rather than deadlocking).

## Worked example

```rust
use plato_constraints::{
    max_length, Constraint, ConstraintEngine, ConstraintResult, ConstraintSeverity,
    ConstraintStatus,
};

let mut engine = ConstraintEngine::new();
engine.add(max_length("short", "Title is short", "title", 10));
engine.add(Constraint::new("c1", "No empty strings"));
engine.register_checker("c1", Box::new(|ctx| {
    let empty = ctx["title"].as_str().is_none_or(str::is_empty);
    let status = if empty { ConstraintStatus::Fail } else { ConstraintStatus::Pass };
    Ok(ConstraintResult::new("c1", status, ConstraintSeverity::Error))
}));

let report = engine.validate(Some(&serde_json::json!({"title": ""})));
assert_eq!((report.total, report.passed, report.errors), (2, 1, 1));

let report = engine.validate(Some(&serde_json::json!({"title": "Hello"})));
assert_eq!((report.passed, report.errors), (2, 0));
```

## API guide

| Item | Signature | Failure mode |
|---|---|---|
| `ConstraintEngine::new()` / `with_fail_fast(bool)` | construction | — |
| `add(constraint)` | register | duplicate id replaces |
| `register_checker(name, CheckerFn)` | `Box<dyn Fn(&Value) -> Result<ConstraintResult, String> + Send + Sync>` | looked up by `check_fn`, then id |
| `max_length/min_length/contains_any/confidence_range(id, name, field, ..)` | built-in constructors | missing/wrong-typed field fails the check |
| `validate(Option<&Value>) -> ValidationReport` | evaluate all | `None` context reads as JSON null |
| `validate_batch(Vec<Value>) -> Vec<ValidationReport>` | per-context | sequential |
| `check_circular_deps()`, `topological_order()` | graph readings | — |
| `get_result(id)`, `failed_constraints()`, `by_tag`, `by_severity`, `stats()`, `reset()` | last-run readings | empty before first `validate` |

`ValidationReport { total, passed, failed, skipped, errors, warnings,
infos, score, duration_ms, results }`. Durations are measured wall
clock; everything else is deterministic given deterministic checkers.

## Honest limitations

- `timeout_ms` and `retry_count` are stored, not enforced (retries use
  `max_retries`, capped at 10, with real sleeps).
- Checkers are trusted in-process closures: no isolation, no fuel, no
  deadline.
- Contexts are `serde_json::Value`; field paths are single keys, not
  JSON Pointer — nested access is the checker's job.
- Results are kept only for the last run; the engine is `&mut` state
  with no concurrent validation.
- Weighted score mixes severities: a failing `Info` constraint drags
  the score exactly as a failing `Error` of equal weight.

## Not this? Look next

- Need forbidden-pattern gating of action strings with P0/P1/P2 order?
  Use [plato-deadband](https://github.com/SuperInstance/plato-deadband).
- Need tile quality gates (freshness, similarity)? Use
  [plato-tile-validate](https://github.com/SuperInstance/plato-tile-validate).
- Need a conserved budget ledger, not assertions? Use
  [conservation-core](https://github.com/SuperInstance/conservation-core).

## Goes with

Recipe: build constraints from policy (`max_length`, custom checkers) →
declare dependencies so cheap checks gate expensive ones → `validate`
each submission context → route on `report.errors`/`skipped`, log
`failed_constraints()` reasons. Companions:
[plato-tile-validate](https://github.com/SuperInstance/plato-tile-validate)
(tile-shaped gates feeding the same accept/reject decision) and
[plato-deadband](https://github.com/SuperInstance/plato-deadband)
(action-string gate in front of execution). Handoff type:
`serde_json::Value` context in, `ValidationReport` out.

## Help improve / expand

- Enforce `timeout_ms` by running checkers on a thread with a deadline;
  done when a sleeping checker fails with a timeout message instead of
  blocking, and existing tests pass.
- JSON Pointer field paths for built-ins, additive to single-key lookup.
- A constraint passing with a failed dependency falsifies the
  propagation rules — submit the constraint set.

## References

- Kahn, A. B. (1962). Topological sorting of large networks.
  *Communications of the ACM* 5(11), 558–562.
- JSON Schema (2020-12) is the neighbouring standard this crate does
  not implement; if declarative schemas fit your problem, prefer it.

MIT. Dependencies: `serde`, `serde_json`.
