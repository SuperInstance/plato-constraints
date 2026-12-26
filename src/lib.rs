//! # plato-constraints
//!
//! Constraint assertion engine with built-in and custom checks,
//! dependency resolution, scoring, and batch validation.
//!
//! A constraint that cannot be checked is reported as failed.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Severity level of a constraint violation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ConstraintSeverity {
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "warning")]
    Warning,
    #[serde(rename = "info")]
    Info,
}

/// Evaluation status of a single constraint check.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ConstraintStatus {
    #[serde(rename = "pass")]
    Pass,
    #[serde(rename = "fail")]
    Fail,
    #[serde(rename = "skip")]
    Skip,
    #[serde(rename = "pending")]
    Pending,
}

/// Result of evaluating one constraint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstraintResult {
    pub constraint_id: String,
    pub status: ConstraintStatus,
    pub severity: ConstraintSeverity,
    pub message: String,
    pub score: f64,
    pub checked_at: f64,
    pub details: HashMap<String, serde_json::Value>,
    pub duration_ms: f64,
}

impl ConstraintResult {
    pub fn new(
        constraint_id: impl Into<String>,
        status: ConstraintStatus,
        severity: ConstraintSeverity,
    ) -> Self {
        Self {
            constraint_id: constraint_id.into(),
            status,
            severity,
            message: String::new(),
            score: 1.0,
            checked_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64(),
            details: HashMap::new(),
            duration_ms: 0.0,
        }
    }
}

/// A single validation rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Constraint {
    pub id: String,
    pub name: String,
    pub check_fn: String,
    pub severity: ConstraintSeverity,
    pub depends_on: Vec<String>,
    pub enabled: bool,
    pub tags: Vec<String>,
    pub timeout_ms: f64,
    pub retry_count: i32,
    pub max_retries: i32,
    pub weight: f64,
    /// Set by the factory functions such as [`max_length`].
    #[serde(default)]
    pub builtin: Option<Builtin>,
}

/// A check the engine can run itself, on one field of a JSON object.
/// A missing field or a field of the wrong type fails.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Builtin {
    /// At most `max` characters.
    MaxLength { field: String, max: usize },
    /// At least `min` characters.
    MinLength { field: String, min: usize },
    /// The string holds at least one of the patterns.
    ContainsAny {
        field: String,
        patterns: Vec<String>,
    },
    /// A number from `min` to `max`, both included.
    Range { field: String, min: f64, max: f64 },
}

impl Builtin {
    fn check(&self, context: &serde_json::Value) -> Result<(), String> {
        let text = |field: &str| {
            context
                .get(field)
                .and_then(|v| v.as_str())
                .ok_or_else(|| format!("field '{field}' is not a string"))
        };
        let (ok, field) = match self {
            Self::MaxLength { field, max } => (text(field)?.chars().count() <= *max, field),
            Self::MinLength { field, min } => (text(field)?.chars().count() >= *min, field),
            Self::ContainsAny { field, patterns } => {
                let value = text(field)?;
                (patterns.iter().any(|p| value.contains(p.as_str())), field)
            }
            Self::Range { field, min, max } => {
                let value = context
                    .get(field)
                    .and_then(|v| v.as_f64())
                    .ok_or_else(|| format!("field '{field}' is not a number"))?;
                (value >= *min && value <= *max, field)
            }
        };
        if ok {
            Ok(())
        } else {
            Err(format!("field '{field}' does not meet the rule"))
        }
    }
}

impl Constraint {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            check_fn: String::new(),
            severity: ConstraintSeverity::Error,
            depends_on: Vec::new(),
            enabled: true,
            tags: Vec::new(),
            timeout_ms: 5000.0,
            retry_count: 0,
            max_retries: 0,
            weight: 1.0,
            builtin: None,
        }
    }
}

/// Aggregated report from a validation run.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ValidationReport {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub score: f64,
    pub duration_ms: f64,
    pub results: Vec<ConstraintResult>,
}

/// Signature for a user-provided checker function.
pub type CheckerFn =
    Box<dyn Fn(&serde_json::Value) -> Result<ConstraintResult, String> + Send + Sync>;

/// Engine that owns constraints, checkers, and results.
pub struct ConstraintEngine {
    constraints: BTreeMap<String, Constraint>,
    checkers: HashMap<String, CheckerFn>,
    results: HashMap<String, ConstraintResult>,
    pub fail_fast: bool,
    executions: usize,
}

impl Default for ConstraintEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ConstraintEngine {
    pub fn new() -> Self {
        Self {
            constraints: BTreeMap::new(),
            checkers: HashMap::new(),
            results: HashMap::new(),
            fail_fast: false,
            executions: 0,
        }
    }

    pub fn with_fail_fast(fail_fast: bool) -> Self {
        Self {
            fail_fast,
            ..Self::new()
        }
    }

    /// Register a constraint. A constraint with the same id is replaced.
    pub fn add(&mut self, constraint: Constraint) {
        self.constraints.insert(constraint.id.clone(), constraint);
    }

    /// Register a named checker function.
    pub fn register_checker(&mut self, name: impl Into<String>, f: CheckerFn) {
        self.checkers.insert(name.into(), f);
    }

    /// Circular dependency chains, at most 100 of them.
    pub fn check_circular_deps(&self) -> Vec<Vec<String>> {
        self.walk().1
    }

    /// Return constraints in dependency order.
    pub fn topological_order(&self) -> Vec<String> {
        self.walk().0
    }

    /// Depth-first walk without recursion: (dependency order, cycles).
    fn walk(&self) -> (Vec<String>, Vec<Vec<String>>) {
        let mut order = Vec::new();
        let mut cycles = Vec::new();
        // false: on the current path; true: finished
        let mut done: HashMap<&str, bool> = HashMap::new();
        for root in self.constraints.values() {
            if done.contains_key(root.id.as_str()) {
                continue;
            }
            done.insert(&root.id, false);
            let mut path: Vec<(&Constraint, usize)> = vec![(root, 0)];
            while let Some(top) = path.last_mut() {
                let (node, next) = *top;
                top.1 += 1;
                let Some(dep) = node.depends_on.get(next) else {
                    done.insert(&node.id, true);
                    order.push(node.id.clone());
                    path.pop();
                    continue;
                };
                let Some(child) = self.constraints.get(dep) else {
                    continue;
                };
                match done.get(child.id.as_str()) {
                    None => {
                        done.insert(&child.id, false);
                        path.push((child, 0));
                    }
                    Some(false) if cycles.len() < 100 => {
                        let from = path.iter().position(|(c, _)| c.id == child.id);
                        let mut cycle: Vec<String> = path[from.unwrap_or(0)..]
                            .iter()
                            .map(|(c, _)| c.id.clone())
                            .collect();
                        cycle.push(child.id.clone());
                        cycles.push(cycle);
                    }
                    _ => {}
                }
            }
        }
        (order, cycles)
    }

    /// Run all enabled constraints against the given context.
    ///
    /// The checker is the one registered under `check_fn`, else under the
    /// constraint id, else the built-in check. A constraint fails if it has
    /// none, or if a dependency is missing, disabled or circular. It is
    /// skipped if a dependency failed or was skipped. Only a pass scores.
    pub fn validate(&mut self, context: Option<&serde_json::Value>) -> ValidationReport {
        let context = context.unwrap_or(&serde_json::Value::Null);
        let start = Instant::now();
        self.results.clear();
        self.executions += 1;
        let mut report = ValidationReport {
            total: self.constraints.values().filter(|c| c.enabled).count(),
            ..Default::default()
        };

        for cid in self.topological_order() {
            let Some(constraint) = self.constraints.get(&cid).filter(|c| c.enabled) else {
                continue;
            };
            let check_start = Instant::now();
            let mut result = ConstraintResult::new(
                cid.clone(),
                ConstraintStatus::Fail,
                constraint.severity.clone(),
            );
            let states: Vec<_> = constraint
                .depends_on
                .iter()
                .map(|d| self.results.get(d).map(|r| &r.status))
                .collect();
            if states
                .iter()
                .any(|s| matches!(s, Some(ConstraintStatus::Fail | ConstraintStatus::Skip)))
            {
                result.status = ConstraintStatus::Skip;
                result.message = "Skipped: dependency failed".to_string();
            } else if states.iter().any(|s| *s != Some(&ConstraintStatus::Pass)) {
                result.message = "Dependency missing, disabled, circular or unfinished".to_string();
            } else {
                self.run(constraint, context, &mut result);
            }

            result.score = if result.status == ConstraintStatus::Pass {
                if result.score.is_finite() {
                    result.score.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            result.duration_ms = check_start.elapsed().as_secs_f64() * 1000.0;

            let status = result.status.clone();
            match status {
                ConstraintStatus::Pass => report.passed += 1,
                ConstraintStatus::Skip => report.skipped += 1,
                _ => {
                    report.failed += 1;
                    match constraint.severity {
                        ConstraintSeverity::Error => report.errors += 1,
                        ConstraintSeverity::Warning => report.warnings += 1,
                        ConstraintSeverity::Info => report.infos += 1,
                    }
                }
            }
            let stop = self.fail_fast
                && status != ConstraintStatus::Pass
                && status != ConstraintStatus::Skip
                && constraint.severity == ConstraintSeverity::Error;
            self.results.insert(cid, result.clone());
            report.results.push(result);
            if stop {
                break;
            }
        }
        // Constraints not reached because of fail_fast
        report.skipped += report.total - report.results.len();

        let weight = |c: &Constraint| {
            if c.weight.is_finite() && c.weight > 0.0 {
                c.weight
            } else {
                0.0
            }
        };
        let enabled = self.constraints.values().filter(|c| c.enabled);
        let total: f64 = enabled.clone().map(weight).sum();
        if total > 0.0 && total.is_finite() {
            report.score = enabled
                .filter_map(|c| self.results.get(&c.id).map(|r| r.score * weight(c)))
                .sum::<f64>()
                / total;
        }
        report.duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        report
    }

    fn run(&self, c: &Constraint, context: &serde_json::Value, result: &mut ConstraintResult) {
        let checker = self
            .checkers
            .get(&c.check_fn)
            .or_else(|| self.checkers.get(&c.id));
        let Some(checker) = checker else {
            match c.builtin.as_ref().map(|b| b.check(context)) {
                Some(Ok(())) => result.status = ConstraintStatus::Pass,
                Some(Err(e)) => result.message = e,
                None => result.message = "No checker registered".to_string(),
            }
            return;
        };
        // At most ten retries, so a bad setting cannot hang the run.
        let retries = c.max_retries.clamp(0, 10) as u64;
        for attempt in 0..=retries {
            match checker(context) {
                Ok(checked) => {
                    result.status = checked.status;
                    result.message = checked.message;
                    result.score = checked.score;
                    result.details = checked.details;
                    return;
                }
                Err(e) => result.message = e,
            }
            if attempt < retries {
                std::thread::sleep(Duration::from_millis(100 * (attempt + 1)));
            }
        }
    }

    /// Validate a batch of contexts.
    pub fn validate_batch(&mut self, contexts: Vec<serde_json::Value>) -> Vec<ValidationReport> {
        contexts
            .into_iter()
            .map(|ctx| self.validate(Some(&ctx)))
            .collect()
    }

    /// Retrieve the result for a single constraint.
    pub fn get_result(&self, constraint_id: &str) -> Option<&ConstraintResult> {
        self.results.get(constraint_id)
    }

    /// Return all constraints that failed in the last validation run.
    pub fn failed_constraints(&self) -> Vec<(&Constraint, &ConstraintResult)> {
        self.results
            .iter()
            .filter(|(_, r)| r.status == ConstraintStatus::Fail)
            .filter_map(|(cid, r)| self.constraints.get(cid).map(|c| (c, r)))
            .collect()
    }

    /// Filter constraints by tag.
    pub fn by_tag(&self, tag: &str) -> Vec<&Constraint> {
        self.constraints
            .values()
            .filter(|c| c.tags.contains(&tag.to_string()))
            .collect()
    }

    /// Filter constraints by severity.
    pub fn by_severity(&self, severity: ConstraintSeverity) -> Vec<&Constraint> {
        self.constraints
            .values()
            .filter(|c| c.severity == severity)
            .collect()
    }

    /// Clear all results.
    pub fn reset(&mut self) {
        self.results.clear();
    }

    /// Engine statistics.
    pub fn stats(&self) -> HashMap<String, serde_json::Value> {
        let enabled = self.constraints.values().filter(|c| c.enabled).count();
        let mut map = HashMap::new();
        map.insert(
            "constraints".to_string(),
            serde_json::to_value(self.constraints.len()).unwrap(),
        );
        map.insert(
            "enabled".to_string(),
            serde_json::to_value(enabled).unwrap(),
        );
        map.insert(
            "checkers".to_string(),
            serde_json::to_value(self.checkers.len()).unwrap(),
        );
        map.insert(
            "results".to_string(),
            serde_json::to_value(self.results.len()).unwrap(),
        );
        map.insert(
            "cycles".to_string(),
            serde_json::to_value(self.check_circular_deps().len()).unwrap(),
        );
        map.insert(
            "executions".to_string(),
            serde_json::to_value(self.executions).unwrap(),
        );
        map
    }
}

/// Factory: constraint that checks maximum string length.
pub fn max_length(
    id: impl Into<String>,
    name: impl Into<String>,
    field: impl Into<String>,
    max: usize,
) -> Constraint {
    let field_name = field.into();
    let mut constraint = Constraint::new(id, name);
    constraint.check_fn = format!("max_length_{}_{}", field_name, max);
    constraint.builtin = Some(Builtin::MaxLength {
        field: field_name,
        max,
    });
    constraint
}

/// Factory: constraint that checks minimum string length.
pub fn min_length(
    id: impl Into<String>,
    name: impl Into<String>,
    field: impl Into<String>,
    min: usize,
) -> Constraint {
    let field_name = field.into();
    let mut constraint = Constraint::new(id, name);
    constraint.check_fn = format!("min_length_{}_{}", field_name, min);
    constraint.builtin = Some(Builtin::MinLength {
        field: field_name,
        min,
    });
    constraint
}

/// Factory: constraint that checks if a string contains any of the given patterns.
pub fn contains_any(
    id: impl Into<String>,
    name: impl Into<String>,
    field: impl Into<String>,
    patterns: Vec<String>,
) -> Constraint {
    let field_name = field.into();
    let mut constraint = Constraint::new(id, name);
    constraint.check_fn = format!("contains_any_{}_{:?}", field_name, patterns);
    constraint.builtin = Some(Builtin::ContainsAny {
        field: field_name,
        patterns,
    });
    constraint
}

/// Factory: constraint that checks a confidence score is within a range.
pub fn confidence_range(
    id: impl Into<String>,
    name: impl Into<String>,
    field: impl Into<String>,
    min: f64,
    max: f64,
) -> Constraint {
    let field_name = field.into();
    let mut constraint = Constraint::new(id, name);
    constraint.check_fn = format!("confidence_range_{}_{}_{}", field_name, min, max);
    constraint.builtin = Some(Builtin::Range {
        field: field_name,
        min,
        max,
    });
    constraint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_engine_add_and_stats() {
        let mut engine = ConstraintEngine::new();
        let c = Constraint::new("c1", "Test Constraint");
        engine.add(c);
        let stats = engine.stats();
        assert_eq!(stats.get("constraints").unwrap().as_u64(), Some(1));
        assert_eq!(stats.get("enabled").unwrap().as_u64(), Some(1));
    }

    #[test]
    fn test_topological_order() {
        let mut engine = ConstraintEngine::new();
        let mut c1 = Constraint::new("c1", "First");
        c1.depends_on = vec!["c2".to_string()];
        engine.add(c1);
        engine.add(Constraint::new("c2", "Second"));
        let order = engine.topological_order();
        assert!(order.contains(&"c1".to_string()));
        assert!(order.contains(&"c2".to_string()));
    }

    #[test]
    fn test_circular_deps() {
        let mut engine = ConstraintEngine::new();
        let mut c1 = Constraint::new("c1", "A");
        c1.depends_on = vec!["c2".to_string()];
        let mut c2 = Constraint::new("c2", "B");
        c2.depends_on = vec!["c1".to_string()];
        engine.add(c1);
        engine.add(c2);
        let cycles = engine.check_circular_deps();
        assert!(!cycles.is_empty());
    }

    #[test]
    fn test_validate_with_checker() {
        let mut engine = ConstraintEngine::new();
        let mut c = Constraint::new("c1", "Always Pass");
        c.check_fn = "pass".to_string();
        engine.add(c);
        engine.register_checker(
            "pass",
            Box::new(|_| {
                Ok(ConstraintResult::new(
                    "c1",
                    ConstraintStatus::Pass,
                    ConstraintSeverity::Error,
                ))
            }),
        );
        let report = engine.validate(None);
        assert_eq!(report.passed, 1);
        assert_eq!(report.total, 1);
    }

    #[test]
    fn test_validate_batch() {
        let mut engine = ConstraintEngine::new();
        let mut c = Constraint::new("c1", "Always Pass");
        c.check_fn = "pass".to_string();
        engine.add(c);
        engine.register_checker(
            "pass",
            Box::new(|_| {
                Ok(ConstraintResult::new(
                    "c1",
                    ConstraintStatus::Pass,
                    ConstraintSeverity::Error,
                ))
            }),
        );
        let contexts = vec![serde_json::json!({}), serde_json::json!({})];
        let reports = engine.validate_batch(contexts);
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].passed, 1);
    }

    #[test]
    fn test_by_tag_and_severity() {
        let mut engine = ConstraintEngine::new();
        let mut c = Constraint::new("c1", "Tagged");
        c.tags = vec!["safety".to_string()];
        c.severity = ConstraintSeverity::Warning;
        engine.add(c);
        let by_tag = engine.by_tag("safety");
        assert_eq!(by_tag.len(), 1);
        let by_sev = engine.by_severity(ConstraintSeverity::Warning);
        assert_eq!(by_sev.len(), 1);
    }

    #[test]
    fn test_factory_functions() {
        let c1 = max_length("id1", "name1", "field1", 10);
        assert!(c1.check_fn.starts_with("max_length_field1_10"));
        let c2 = min_length("id2", "name2", "field2", 5);
        assert!(c2.check_fn.starts_with("min_length_field2_5"));
        let c3 = contains_any(
            "id3",
            "name3",
            "field3",
            vec!["a".to_string(), "b".to_string()],
        );
        assert!(c3.check_fn.starts_with("contains_any_field3_"));
        let c4 = confidence_range("id4", "name4", "field4", 0.0, 1.0);
        assert!(c4.check_fn.starts_with("confidence_range_field4_0_1"));
    }
}

#[cfg(test)]
mod fail_safe_tests {
    use super::*;
    use serde_json::json;

    fn failing() -> CheckerFn {
        Box::new(|_| {
            Ok(ConstraintResult::new(
                "x",
                ConstraintStatus::Fail,
                ConstraintSeverity::Error,
            ))
        })
    }

    #[test]
    fn checker_registered_under_the_id_is_called() {
        let mut e = ConstraintEngine::new();
        e.add(Constraint::new("c1", "n"));
        e.register_checker("c1", failing());
        let r = e.validate(None);
        assert_eq!((r.failed, r.errors, r.skipped, r.score), (1, 1, 0, 0.0));
    }

    #[test]
    fn missing_checker_fails() {
        let mut e = ConstraintEngine::new();
        e.add(Constraint::new("c1", "n"));
        assert_eq!(e.validate(None).errors, 1);
    }

    #[test]
    fn built_in_checks_run_and_match_plain_code() {
        let mut seed = 1u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) % n
        };
        for _ in 0..500 {
            let s: String = (0..next(6))
                .map(|_| ['a', 'b', 'é'][next(3) as usize])
                .collect();
            let n = next(6) as usize;
            let x = next(10) as f64 / 10.0;
            let ctx = json!({"s": s, "x": x});
            for (c, want) in [
                (max_length("c", "n", "s", n), s.chars().count() <= n),
                (min_length("c", "n", "s", n), s.chars().count() >= n),
                (
                    contains_any("c", "n", "s", vec!["ab".into(), "é".into()]),
                    s.contains("ab") || s.contains('é'),
                ),
                (
                    confidence_range("c", "n", "x", 0.2, 0.6),
                    (0.2..=0.6).contains(&x),
                ),
                (max_length("c", "n", "missing", n), false),
                (confidence_range("c", "n", "s", 0.0, 1.0), false),
            ] {
                let mut e = ConstraintEngine::new();
                e.add(c);
                let r = e.validate(Some(&ctx));
                assert_eq!(
                    (r.passed, r.errors),
                    (want as usize, !want as usize),
                    "{ctx}"
                );
            }
        }
    }

    #[test]
    fn nothing_runs_behind_a_failed_or_missing_dependency() {
        let pass = || -> CheckerFn {
            Box::new(|_| {
                Ok(ConstraintResult::new(
                    "x",
                    ConstraintStatus::Pass,
                    ConstraintSeverity::Error,
                ))
            })
        };
        let mut e = ConstraintEngine::new();
        e.register_checker("p", pass());
        e.register_checker("f", failing());
        for (id, check, dep) in [
            ("a", "f", None),
            ("b", "p", Some("a")),
            ("c", "p", Some("b")),
            ("d", "p", Some("gone")),
        ] {
            let mut c = Constraint::new(id, id);
            c.check_fn = check.into();
            c.depends_on = dep.into_iter().map(String::from).collect();
            e.add(c);
        }
        let r = e.validate(None);
        assert_eq!((r.passed, r.failed, r.skipped), (0, 2, 2));
    }

    #[test]
    fn long_and_circular_chains_do_not_overflow() {
        let mut e = ConstraintEngine::new();
        for i in 0..100_000 {
            let mut c = Constraint::new(format!("{i:06}"), "n");
            c.depends_on = vec![format!("{:06}", (i + 1) % 100_000)];
            e.add(c);
        }
        assert_eq!(e.check_circular_deps().len(), 1);
        let r = e.validate(None);
        assert_eq!(r.passed, 0);
        assert!(r.errors >= 1);
    }
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
