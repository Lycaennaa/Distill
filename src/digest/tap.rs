use super::parser::{compact_text, strip_ansi};
use super::test::{TestFailure, TestSummary};

const MAX_FAILURE_NAME_CHARS: usize = 512;
const MAX_FAILURE_REASON_CHARS: usize = 512;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TapParser {
    run: Option<TapRun>,
    finished: bool,
}

#[derive(Debug)]
pub(super) struct TapSummary {
    pub(super) counts: TestSummary,
    pub(super) failures: Vec<TestFailure>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TapRun {
    invalid: bool,
    summary_plan_seen: bool,
    tests: Option<u32>,
    passed: Option<u32>,
    failed: Option<u32>,
    cancelled: Option<u32>,
    skipped: Option<u32>,
    todo: Option<u32>,
    current_failure: Option<TapFailure>,
    failures: Vec<TapFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TapFailure {
    name: String,
    reason: Option<String>,
    error_block_indent: Option<usize>,
    todo: bool,
}

pub(super) fn is_tap_header(text: &str) -> bool {
    let clean = strip_ansi(text);
    compact_text(clean.as_ref()) == "TAP version 13"
}
impl TapParser {
    pub(super) fn ingest(&mut self, text: &str) -> Option<TapSummary> {
        let clean = strip_ansi(text);
        let normalized = compact_text(clean.as_ref());
        if normalized == "TAP version 13" {
            if let Some(run) = &mut self.run {
                run.invalid = true;
            } else if !self.finished {
                self.run = Some(TapRun::default());
            }
            return None;
        }
        if self.finished {
            return None;
        }
        let duration_valid = normalized
            .strip_prefix("# duration_ms ")
            .and_then(|value| value.parse::<f64>().ok())
            .is_some_and(|duration| duration.is_finite() && duration >= 0.0);
        if duration_valid && self.run.as_ref().is_some_and(TapRun::has_summary_counts) {
            self.finished = true;
            let run = self.run.take()?;
            return run.finish(duration_valid);
        }
        let run = self.run.as_mut()?;
        run.ingest_line(clean.as_ref(), &normalized);
        None
    }
    pub(super) const fn is_active(&self) -> bool {
        self.run.is_some() && !self.finished
    }
}

impl TapRun {
    fn ingest_line(&mut self, raw: &str, normalized: &str) {
        if raw.starts_with("1..")
            && normalized
                .strip_prefix("1..")
                .is_some_and(|count| count.parse::<u32>().is_ok())
        {
            self.finish_current_failure();
            self.summary_plan_seen = true;
            return;
        }
        if self.summary_plan_seen && raw.starts_with("# ") && self.ingest_count(normalized) {
            return;
        }
        if let Some(failure) = parse_failure(raw) {
            self.finish_current_failure();
            self.current_failure = Some(failure);
            return;
        }
        if let Some(failure) = &mut self.current_failure {
            failure.ingest_diagnostic_line(raw, normalized);
        }
    }

    fn ingest_count(&mut self, line: &str) -> bool {
        let Some(fields) = line.strip_prefix("# ") else {
            return false;
        };
        let Some((name, value)) = fields.split_once(' ') else {
            return false;
        };
        let slot = match name {
            "tests" => &mut self.tests,
            "pass" => &mut self.passed,
            "fail" => &mut self.failed,
            "cancelled" => &mut self.cancelled,
            "skipped" => &mut self.skipped,
            "todo" => &mut self.todo,
            _ => return false,
        };
        let Some(value) = value.parse::<u32>().ok() else {
            self.invalid = true;
            return true;
        };
        if !set_count(slot, value) {
            self.invalid = true;
        }
        true
    }

    fn finish_current_failure(&mut self) {
        if let Some(failure) = self.current_failure.take()
            && !failure.todo
        {
            self.failures.push(failure);
        }
    }

    const fn has_summary_counts(&self) -> bool {
        self.tests.is_some()
            && self.passed.is_some()
            && self.failed.is_some()
            && self.cancelled.is_some()
            && self.skipped.is_some()
            && self.todo.is_some()
    }

    fn finish(mut self, duration_valid: bool) -> Option<TapSummary> {
        self.finish_current_failure();
        if self.invalid || !duration_valid {
            return None;
        }
        let tests = self.tests?;
        let passed = self.passed?;
        let failed = self.failed?;
        let cancelled = self.cancelled?;
        let skipped = self.skipped?;
        let todo = self.todo?;
        let observed = passed
            .checked_add(failed)?
            .checked_add(cancelled)?
            .checked_add(skipped)?
            .checked_add(todo)?;
        if observed != tests {
            return None;
        }

        let failures = if u32::try_from(self.failures.len()).ok() == Some(failed) {
            self.failures
                .into_iter()
                .map(|failure| TestFailure {
                    name: failure.name,
                    source: None,
                    line: None,
                    reason: failure.reason,
                })
                .collect()
        } else {
            Vec::new()
        };
        Some(TapSummary {
            counts: TestSummary {
                observed: true,
                executed: tests,
                passed,
                failed,
                skipped,
                cancelled,
                todo,
            },
            failures,
        })
    }
}

impl TapFailure {
    fn ingest_diagnostic_line(&mut self, raw: &str, normalized: &str) {
        let indentation = raw
            .chars()
            .take_while(|character| character.is_whitespace())
            .count();
        if let Some(block_indent) = self.error_block_indent {
            if raw.trim().is_empty() {
                return;
            }
            if indentation > block_indent {
                self.append_reason(raw.trim());
                return;
            }
            self.error_block_indent = None;
        }
        let Some(value) = normalized.strip_prefix("error:") else {
            return;
        };
        let value = value.trim();
        if value.starts_with('|') || value.starts_with('>') {
            self.error_block_indent = Some(indentation);
        } else {
            let value = yaml_scalar(value);
            if !value.is_empty() {
                self.reason = Some(limit_chars(&compact_text(&value), MAX_FAILURE_REASON_CHARS));
            }
        }
    }

    fn append_reason(&mut self, line: &str) {
        let line = compact_text(line);
        if line.is_empty() {
            return;
        }
        let reason = self.reason.get_or_insert_with(String::new);
        if !reason.is_empty() && reason.chars().count() < MAX_FAILURE_REASON_CHARS {
            reason.push(' ');
        }
        let remaining = MAX_FAILURE_REASON_CHARS.saturating_sub(reason.chars().count());
        reason.extend(line.chars().take(remaining));
    }
}

fn parse_failure(raw: &str) -> Option<TapFailure> {
    let line = raw.trim_start();
    let rest = line.strip_prefix("not ok ")?;
    let (number, description) = rest.split_once(' ')?;
    let number = number.parse::<u32>().ok()?;
    let description = description.strip_prefix("- ").unwrap_or(description).trim();
    let todo = description.contains(" # TODO");
    let name = description
        .split_once(" # ")
        .map_or(description, |(name, _)| name)
        .trim();
    let name = if name.is_empty() {
        format!("test {number}")
    } else {
        name.to_owned()
    };
    Some(TapFailure {
        name: limit_chars(&name, MAX_FAILURE_NAME_CHARS),
        reason: None,
        error_block_indent: None,
        todo,
    })
}

fn set_count(slot: &mut Option<u32>, value: u32) -> bool {
    (*slot).map_or_else(
        || {
            *slot = Some(value);
            true
        },
        |previous| previous == value,
    )
}

fn yaml_scalar(value: &str) -> String {
    value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
        .map_or_else(
            || {
                value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .map_or_else(|| value.to_owned(), str::to_owned)
            },
            |value| value.replace("''", "'"),
        )
}

fn limit_chars(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_complete_tap(lines: &[&str]) -> Option<TapSummary> {
        let mut parser = TapParser::default();
        lines.iter().find_map(|line| parser.ingest(line))
    }

    #[test]
    fn parses_complete_node_totals_and_failure_reason() {
        let summary = parse_complete_tap(&[
            "TAP version 13",
            "# Subtest: passing fixture",
            "ok 1 - passing fixture",
            "# Subtest: known failing fixture",
            "not ok 2 - known failing fixture",
            "  ---",
            "  error: |-",
            "    Expected values to be strictly equal:",
            "",
            "    1 !== 2",
            "  ...",
            "# Subtest: skipped fixture",
            "ok 3 - skipped fixture # SKIP observing TAP output",
            "1..3",
            "# tests 3",
            "# suites 0",
            "# pass 1",
            "# fail 1",
            "# cancelled 0",
            "# skipped 1",
            "# todo 0",
            "# duration_ms 961.682333",
        ])
        .expect("complete TAP summary");

        assert_eq!(summary.counts.executed(), 3);
        assert_eq!(summary.counts.passed(), 1);
        assert_eq!(summary.counts.failed(), 1);
        assert_eq!(summary.counts.skipped(), 1);
        assert_eq!(summary.failures.len(), 1);
        assert_eq!(summary.failures[0].name(), "known failing fixture");
        assert_eq!(
            summary.failures[0].reason(),
            Some("Expected values to be strictly equal: 1 !== 2")
        );
    }

    #[test]
    fn preserves_nested_tap_failures_without_discarding_parent_details() {
        let summary = parse_complete_tap(&[
            "TAP version 13",
            "    not ok 1 - nested failure",
            "      ---",
            "      error: |-",
            "        Expected values to be strictly equal:",
            "        1 !== 2",
            "      ...",
            "not ok 1 - outer suite",
            "  ---",
            "  failureType: 'subtestsFailed'",
            "  error: '1 subtest failed'",
            "  ...",
            "not ok 2 - top-level failure",
            "  ---",
            "  error: |-",
            "    Expected values to be strictly equal:",
            "    3 !== 4",
            "  ...",
            "1..2",
            "# tests 3",
            "# pass 0",
            "# fail 3",
            "# cancelled 0",
            "# skipped 0",
            "# todo 0",
            "# duration_ms 658.66475",
        ])
        .expect("complete nested TAP summary");

        assert_eq!(summary.counts.failed(), 3);
        assert_eq!(
            summary
                .failures
                .iter()
                .map(TestFailure::name)
                .collect::<Vec<_>>(),
            ["nested failure", "outer suite", "top-level failure"]
        );
        assert_eq!(summary.failures[1].reason(), Some("1 subtest failed"));
    }

    #[test]
    fn waits_for_complete_consistent_totals_and_ignores_unmarked_output() {
        let mut parser = TapParser::default();
        assert!(parser.ingest("not ok 1 - fake output").is_none());
        for line in [
            "TAP version 13",
            "not ok 1 - incomplete",
            "1..1",
            "# tests 1",
            "# fail 1",
        ] {
            assert!(parser.ingest(line).is_none());
        }
        assert!(parser.ingest("# duration_ms 1.0").is_none());

        assert!(
            parse_complete_tap(&[
                "TAP version 13",
                "1..2",
                "# tests 2",
                "# pass 1",
                "# fail 0",
                "# cancelled 0",
                "# skipped 0",
                "# todo 0",
                "# duration_ms 1.0",
            ])
            .is_none()
        );
    }

    #[test]
    fn reports_todo_and_cancelled_counts_separately() {
        let summary = parse_complete_tap(&[
            "TAP version 13",
            "not ok 1 - pending # TODO later",
            "1..1",
            "# tests 1",
            "# pass 0",
            "# fail 0",
            "# cancelled 0",
            "# skipped 0",
            "# todo 1",
            "# duration_ms 1.0",
        ])
        .expect("complete TODO summary");

        assert_eq!(summary.counts.todo(), 1);
        assert_eq!(summary.failures, Vec::<TestFailure>::new());
    }

    #[test]
    fn diagnostic_comments_do_not_corrupt_tap_summary() {
        let summary = parse_complete_tap(&[
            "TAP version 13",
            "# # tests 99",
            "# Subtest: passes",
            "ok 1 - passes",
            "  ---",
            "    duration_ms: 10.0",
            "    type: 'test'",
            "    ...",
            "# Subtest: diagnostic comment resembles a summary counter",
            "not ok 2 - diagnostic comment resembles a summary counter",
            "# tests 99",
            "  ---",
            "    duration_ms: 1.0",
            "    type: 'test'",
            "    failureType: 'testCodeFailure'",
            "    error: 'intentional failure'",
            "    code: 'ERR_TEST_FAILURE'",
            "    ...",
            "1..2 ",
            "# tests 2",
            "# suites 0",
            "# pass 1",
            "# fail 1",
            "# cancelled 0",
            "# skipped 0",
            "# todo 0",
            "# duration_ms 1.0",
        ])
        .expect("complete TAP summary");
        assert_eq!(summary.counts.executed(), 2);
        assert_eq!(summary.counts.passed(), 1);
        assert_eq!(summary.counts.failed(), 1);
        assert_eq!(
            summary.failures.first().map(TestFailure::name),
            Some("diagnostic comment resembles a summary counter")
        );
    }
}
