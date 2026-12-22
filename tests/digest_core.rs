use distill::{
    Diagnostic, DiagnosticLocation, Digest, FALLBACK_LINE_LIMIT, OutputLine, Severity, Stream,
    compact_text,
};

#[test]
fn parses_and_groups_repeated_locations() {
    let mut digest = Digest::default();
    digest.ingest(&OutputLine::new(
        Stream::Stdout,
        0,
        "Sources/Foo.swift:9:3: warning: use let",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        0,
        "Sources/Foo.swift:4:1: warning: use let",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        1,
        "Sources/Foo.swift:4:1: warning: use let",
    ));

    let groups = digest.diagnostics();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].locations().len(), 2);
    assert_eq!(
        groups[0].render(),
        "Sources/Foo.swift: warning (lines 4, 9): use let"
    );
    assert_eq!(groups[0].locations()[0].count(), 2);
}

#[test]
fn sorts_severity_then_source_and_line() {
    let mut digest = Digest::default();
    digest.add_diagnostic(&Diagnostic::new(
        Severity::Warning,
        Some("b.swift".to_owned()),
        Some(1),
        None,
        "warning",
    ));
    digest.add_diagnostic(&Diagnostic::new(
        Severity::Error,
        Some("z.swift".to_owned()),
        Some(10),
        None,
        "error",
    ));
    digest.add_diagnostic(&Diagnostic::new(
        Severity::Error,
        Some("a.swift".to_owned()),
        Some(20),
        None,
        "error",
    ));

    digest.add_diagnostic(&Diagnostic::new(
        Severity::Error,
        Some("same.swift".to_owned()),
        Some(20),
        None,
        "later error",
    ));
    digest.add_diagnostic(&Diagnostic::new(
        Severity::Error,
        Some("same.swift".to_owned()),
        Some(10),
        None,
        "earlier error",
    ));
    let groups = digest.diagnostics();
    assert_eq!(groups[0].source(), Some("a.swift"));
    assert_eq!(groups[1].source(), Some("same.swift"));
    assert_eq!(groups[1].locations()[0].line(), Some(10));
    assert_eq!(groups[2].source(), Some("same.swift"));
    assert_eq!(groups[2].locations()[0].line(), Some(20));
    assert_eq!(groups[3].source(), Some("z.swift"));
    assert_eq!(groups[4].severity(), Severity::Warning);
}

#[test]
fn fallback_uses_bounded_tails_and_deterministic_stream_order() {
    let mut digest = Digest::default();
    for ordinal in 0..25 {
        digest.ingest(&OutputLine::new(
            Stream::Stdout,
            ordinal,
            format!("out {ordinal}"),
        ));
        digest.ingest(&OutputLine::new(
            Stream::Stderr,
            ordinal,
            format!("err {ordinal}"),
        ));
    }

    let lines = digest.fallback_lines(false);
    assert_eq!(lines.len(), FALLBACK_LINE_LIMIT);
    assert_eq!(lines.first().map(OutputLine::stream), Some(Stream::Stderr));
    assert_eq!(lines.first().map(OutputLine::ordinal), Some(15));
    assert_eq!(lines.last().map(OutputLine::stream), Some(Stream::Stdout));
    assert_eq!(lines.last().map(OutputLine::ordinal), Some(24));
}

#[test]
fn strips_ansi_and_compacts_control_separated_text() {
    assert_eq!(
        compact_text("\u{1b}[31merror\u{1b}[0m\tmessage"),
        "error message"
    );
}

#[test]
fn parses_xcode_list_sections_and_test_summary() {
    let mut digest = Digest::default();
    for (ordinal, text) in [
        (0, "Information about project \"Demo\":"),
        (1, "    Targets:"),
        (2, "        Demo"),
        (3, "    Build Configurations:"),
        (4, "        Debug"),
        (5, "    Schemes:"),
        (6, "        Demo"),
    ] {
        digest.ingest(&OutputLine::new(Stream::Stdout, ordinal, text));
    }
    let sections = digest.xcode().list_sections();
    assert_eq!(sections.len(), 4);
    assert_eq!(sections[0].kind(), distill::ListSectionKind::Project);
    assert_eq!(sections[0].values(), &["Demo"]);
    assert_eq!(sections[1].kind(), distill::ListSectionKind::Targets);
    assert_eq!(sections[1].values(), &["Demo"]);
    assert_eq!(sections[2].values(), &["Debug"]);
    assert_eq!(sections[3].kind(), distill::ListSectionKind::Schemes);

    digest.ingest(&OutputLine::new(
        Stream::Stdout,
        7,
        "Test Case '-[DemoTests testOne]' passed (0.001 seconds).",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stdout,
        8,
        "Test Case '-[DemoTests testTwo]' failed: assertion failed",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stdout,
        9,
        "Executed 2 tests, with 1 failure (0 unexpected) in 0.2 seconds",
    ));
    assert_eq!(digest.test_summary().passed(), 1);
    assert_eq!(digest.test_summary().failed(), 1);
    assert_eq!(digest.test_failures().len(), 1);
    assert_eq!(digest.test_failures()[0].reason(), Some("assertion failed"));
}

#[test]
fn retains_aggregate_xcode_counts_when_case_lines_are_absent() {
    let mut digest = Digest::default();
    digest.ingest(&OutputLine::new(
        Stream::Stdout,
        0,
        "Executed 0 tests, with 0 failures (0 unexpected) in 0.0 seconds",
    ));
    assert!(digest.test_summary().has_tests());
    assert_eq!(digest.test_summary().passed(), 0);
    assert_eq!(digest.test_summary().failed(), 0);

    digest.ingest(&OutputLine::new(
        Stream::Stdout,
        1,
        "Executed 4 tests, with 1 failure (0 unexpected) in 0.2 seconds (1 skipped)",
    ));
    assert_eq!(digest.test_summary().executed(), 4);
    assert_eq!(digest.test_summary().passed(), 3);
    assert_eq!(digest.test_summary().failed(), 1);
    assert_eq!(digest.test_summary().skipped(), 1);
}

#[test]
fn kotlin_short_form_errors_become_diagnostics_with_relative_source() {
    let root = std::env::temp_dir().join(format!("distill-kotlin-digest-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("create fixture root");
    let root = std::fs::canonicalize(&root).expect("canonicalize temp root");
    let source = root.join("app/src/main/kotlin/com/example/MainActivity.kt");
    std::fs::create_dir_all(source.parent().expect("kotlin file parent")).expect("create fixture");
    std::fs::write(&source, "package com.example\n").expect("write fixture");
    let source_text = source.to_string_lossy().into_owned();
    let mut digest = Digest::default();
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        0,
        format!("e: file://{source_text}:90:28 Unresolved reference 'DONT_KILL_INSTANCE'."),
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        1,
        "> Task :app:compileReleaseKotlin FAILED",
    ));
    assert!(digest.has_diagnostics());
    let groups = digest.diagnostics();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].severity(), Severity::Error);
    assert_eq!(groups[0].locations()[0].line(), Some(90));
    assert_eq!(groups[0].locations()[0].column(), Some(28));
    assert!(
        groups[0]
            .message()
            .contains("Unresolved reference 'DONT_KILL_INSTANCE'")
    );
    assert_eq!(
        groups[0].render_relative_to(&root),
        "app/src/main/kotlin/com/example/MainActivity.kt: error:90: Unresolved reference 'DONT_KILL_INSTANCE'."
    );
    drop(std::fs::remove_dir_all(&root));
}

/// `SwiftPM` driver summaries carry huge, environment-dependent command lines
/// and never name a source location; the real compiler diagnostics on the
/// lines around them are what must survive instead.
#[test]
fn swiftpm_driver_summary_lines_are_not_diagnostics() {
    let mut digest = Digest::default();
    // Driver summaries: unlocated, and carrying compiler command-line payload.
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        0,
        "error: SwiftCompile normal arm64 failed with a nonzero exit code. Command line:     cd /Users/example/project",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        1,
        "error: Failed frontend command: /usr/bin/swift-frontend -frontend -emit-module -target arm64-apple-macosx14.0 --secret-flag",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        2,
        "error: /usr/bin/swift-frontend -frontend -emit-module -target arm64-apple-macosx14.0 --secret-flag",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        3,
        "error: SwiftEmitModule normal arm64 Emitting module for Bad failed with a nonzero exit code.",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        4,
        "error: SwiftDriver normal arm64 failed with a nonzero exit code. Command line: cd /Users/example/project",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        5,
        "warning: 'swift-repro': /usr/bin/swift-frontend -frontend -c -primary-file /Users/example/project/Package.swift -target arm64-apple-macosx14.0",
    ));
    // A task name the old prefix list did not know also drops: the rule is
    // structural (unlocated + command-line payload), not a vocabulary list.
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        6,
        "error: SwiftCompileJob normal arm64 failed with a nonzero exit code. Command line: cd /Users/example/project",
    ));
    // Located compiler errors survive, even with the same payload wording.
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        7,
        "/Users/example/project/Sources/App/main.swift:2:18: error: cannot convert value of type 'String' to specified type 'Int'",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        8,
        "/Users/example/project/Sources/App/main.swift:9:1: error: Command line: expected expression",
    ));
    let groups = digest.diagnostics();
    assert_eq!(groups.len(), 2);
    let first = groups.first().expect("first diagnostic group");
    assert_eq!(
        first.source(),
        Some("/Users/example/project/Sources/App/main.swift")
    );
    assert_eq!(
        first.locations().first().and_then(DiagnosticLocation::line),
        Some(2)
    );
    assert_eq!(
        first
            .locations()
            .first()
            .and_then(DiagnosticLocation::column),
        Some(18)
    );
    assert_eq!(first.severity(), Severity::Error);
    assert_eq!(
        first.message(),
        "cannot convert value of type 'String' to specified type 'Int'"
    );
    let second = groups.get(1).expect("second diagnostic group");
    assert_eq!(
        second.source(),
        Some("/Users/example/project/Sources/App/main.swift")
    );
    assert_eq!(
        second
            .locations()
            .first()
            .and_then(DiagnosticLocation::line),
        Some(9)
    );
    assert_eq!(second.message(), "Command line: expected expression");
}

/// Driver-summary lines that never parse as diagnostics must also stay out of
/// the fallback tails: a failed run whose only output is driver noise would
/// otherwise re-emit the huge command lines verbatim.
#[test]
fn swiftpm_driver_summary_lines_stay_out_of_fallback() {
    let mut digest = Digest::default();
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        0,
        "error: SwiftCompile normal arm64 failed with a nonzero exit code. Command line:     cd /Users/example/project",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        1,
        "Failed frontend command:",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        2,
        "/usr/bin/swift-frontend -frontend -emit-module -target arm64-apple-macosx14.0 --secret-flag",
    ));
    // Colorized driver lines (ANSI around the severity token) must drop
    // too: fallback lines are raw captured bytes, unlike DIAG parsing.
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        3,
        "\u{1b}[1;31merror:\u{1b}[0m SwiftCompile normal arm64 failed with a nonzero exit code. Command line:     cd /Users/example/project",
    ));
    digest.ingest(&OutputLine::new(
        Stream::Stderr,
        4,
        "\u{1b}[1;31merror:\u{1b}[0m Build failed",
    ));
    digest.ingest(&OutputLine::new(Stream::Stderr, 5, "error: Build failed"));
    let fallback = digest.fallback_lines(false);
    assert_eq!(fallback.len(), 2);
    assert_eq!(
        fallback[0].text(),
        "\u{1b}[1;31merror:\u{1b}[0m Build failed"
    );
    assert_eq!(fallback[1].text(), "error: Build failed");
    assert!(
        digest
            .diagnostics()
            .iter()
            .any(|group| group.message() == "Build failed")
    );
}
