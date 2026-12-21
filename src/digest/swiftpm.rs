use super::model::Diagnostic;
use super::parser::strip_ansi;

/// Payload markers that only appear in `SwiftPM` driver summaries (unlocated
/// lines echoing a compiler command or failure), never in a located source
/// diagnostic.
const COMMAND_LINE_MARKERS: [&str; 4] = [
    "Command line:",
    " -frontend ",
    "failed with a nonzero exit code",
    "Failed frontend command",
];

/// True when `diagnostic` is a `SwiftPM` driver summary: unlocated (no
/// `path:line` prefix) and carrying a compiler command line. Such lines only
/// duplicate a failure the located diagnostics already report, and their
/// command lines are huge and environment-dependent. Located diagnostics are
/// never suppressed, whatever their message contains.
#[must_use]
pub(super) fn is_swiftpm_driver_summary(diagnostic: &Diagnostic) -> bool {
    diagnostic.source().is_none()
        && diagnostic.line().is_none()
        && COMMAND_LINE_MARKERS
            .iter()
            .any(|marker| diagnostic.message().contains(marker))
}

/// True when a raw output line is a `SwiftPM` driver summary: a bare severity
/// token with command-line payload, or a driver line that never parses as a
/// diagnostic (for example `Failed frontend command:` or a raw
/// `swift-frontend` invocation). Used to keep such lines out of fallback
/// output, which is emitted verbatim when no diagnostic survives.
#[must_use]
pub(super) fn is_driver_summary_line(raw: &str) -> bool {
    // Fallback lines are raw captured bytes (the DIAG path strips ANSI
    // before matching), so normalize here or colorized driver lines slip
    // past the prefix checks below.
    let text = strip_ansi(raw);
    if text.starts_with("Failed frontend command:") || text.contains(" -frontend ") {
        return true;
    }
    let Some(rest) = text
        .strip_prefix("error: ")
        .or_else(|| text.strip_prefix("warning: "))
    else {
        return false;
    };
    COMMAND_LINE_MARKERS
        .iter()
        .any(|marker| rest.contains(marker))
}
