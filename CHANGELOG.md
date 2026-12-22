# Changelog

Notable user-visible changes are recorded here.

## Unreleased

- Add x86_64 Linux GNU support and native Linux CI.
- Add Cargo check and run support, including forwarding arguments after `--` to the launched program.
- Surface Kotlin `e:`/`w:` compiler diagnostics (for example, `Unresolved reference`) in normal `DIAG` output on Gradle failures, without `--save-log`.
- Surface located Swift compiler errors as `DIAG` records on default `swift build`/`swift test` failures instead of only `DIAG: <unknown>: error: Build failed`; SwiftPM driver summaries and command lines are no longer emitted as diagnostics.
- Emit `TEST` totals and failure details for default `xcode test` runs; `xcodebuild -quiet` previously suppressed the `Test Case`/`Executed` lines Distill parses, so test results were hidden. `xcode build` still injects `-quiet`, and user-supplied `-quiet` is still forwarded unchanged.

## v3.0.0

- Bound Gradle JUnit aggregation by observed tasks, directory entries, and invocation-wide file/byte limits; incomplete summaries are omitted.
- Use configured Gradle subproject directories for JUnit reports and reject unresolved mappings and paths outside the project root.
- Preserve timeout and interrupt results when Gradle report collection stops.
- Run arbitrary Gradle tasks through the project's wrapper. The new public `Tool::Gradle` and `RootKind::GradleWrapper` variants are source-breaking.
- Document Cargo installation from Git, including tag pinning.
- Add Cargo xtask support. The public `Action::Xtask` variant is source-breaking, requiring major version 2.1.0.
- Add Cargo install support with validated local `--path` discovery.
- Add a Windows x64 release package; Xcode actions remain macOS-only.
- Allow untrusted `FILE_ADD_SUBDIRECTORY` access on non-final Windows log-path ancestors while keeping the final destination parent and private log ACLs strict.
- Preserve Windows timeout and cancellation results when forced child exits report platform-specific codes.
- Windows release assets now provide `distill.exe` directly instead of a ZIP.
