use plato_constraints::{max_length, Constraint, ConstraintEngine};

#[test]
fn unchecked_constraint_fails() {
    let mut e = ConstraintEngine::new();
    e.add(Constraint::new("orphan", "No checker"));
    let r = e.validate(Some(&serde_json::json!({})));
    assert_eq!((r.passed, r.failed), (0, 1));
}

#[test]
fn dependency_failure_skips_dependent() {
    let mut e = ConstraintEngine::new();
    e.add(max_length("a", "short", "title", 3));
    let mut dep = max_length("b", "also short", "title", 10);
    dep.depends_on = vec!["a".into()];
    e.add(dep);
    let r = e.validate(Some(&serde_json::json!({"title": "much too long"})));
    assert_eq!(r.skipped, 1);
    assert_eq!(r.errors, 1);
}

#[test]
fn missing_dependency_fails_not_skips() {
    let mut e = ConstraintEngine::new();
    let mut dep = max_length("b", "short", "title", 10);
    dep.depends_on = vec!["ghost".into()];
    e.add(dep);
    let r = e.validate(Some(&serde_json::json!({"title": "ok"})));
    assert_eq!((r.failed, r.skipped), (1, 0));
}
