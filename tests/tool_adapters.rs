#![allow(
    clippy::panic_in_result_fn,
    reason = "fixture tests use assertions for readable failure output"
)]
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use distill::{CommandBuildError, DiscoveryError, RootKind, command_for, parse};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

fn fixture(name: &str) -> TestResult<PathBuf> {
    let id = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
    let root =
        std::env::temp_dir().join(format!("distill-phase2-{name}-{}-{id}", std::process::id()));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(&root)?;
    Ok(fs::canonicalize(root)?)
}

fn invocation(cwd: &Path, args: &[&str]) -> TestResult<distill::Invocation> {
    let mut values = vec![
        OsString::from("distill"),
        OsString::from("--cwd"),
        cwd.as_os_str().to_owned(),
    ];
    values.extend(args.iter().map(OsString::from));
    parse(values).map_err(|error| io::Error::other(error.to_string()).into())
}

fn run_distill(arguments: &[&str], path: &Path) -> TestResult<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_distill"))
        .args(arguments)
        .env("PATH", path)
        .output()?)
}

#[test]
fn explicit_cargo_manifest_selects_its_root() -> TestResult {
    let root = fixture("cargo")?;
    let nested = root.join("src").join("nested");
    fs::create_dir_all(&nested)?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )?;

    let spec = command_for(&invocation(
        &nested,
        &[
            "cargo",
            "build",
            "--",
            "--manifest-path",
            "../../Cargo.toml",
            "--all-features",
        ],
    )?)?;
    assert_eq!(spec.cwd(), Some(root.as_path()));
    assert_eq!(spec.arguments().first(), Some(&OsString::from("build")));
    assert_eq!(spec.arguments().get(1), Some(&OsString::from("--quiet")));
    assert_eq!(
        spec.arguments().last(),
        Some(&OsString::from("--all-features"))
    );

    let Some(manifest_index) = spec
        .arguments()
        .iter()
        .position(|argument| argument == "--manifest-path")
    else {
        return Err(io::Error::other("manifest argument should be forwarded").into());
    };
    assert_eq!(
        spec.arguments().get(manifest_index.saturating_add(1)),
        Some(&root.join("Cargo.toml").into_os_string())
    );
    drop(fs::remove_dir_all(root));
    Ok(())
}

#[test]
fn cargo_install_resolves_local_path_and_propagates_child_status() -> TestResult {
    let root = fixture("cargo-install")?;
    let package = root.join("local-package");
    fs::create_dir(&package)?;
    fs::write(
        package.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )?;
    let bin = root.join("bin");
    fs::create_dir(&bin)?;
    let fake_cargo = bin.join("cargo");
    fs::write(
        &fake_cargo,
        r#"#!/bin/sh
case "$*" in
  *--fail-install*)
    printf '%s\n' '{"reason":"compiler-message","message":{"message":"missing function","level":"error","code":{"code":"E0599"},"spans":[{"file_name":"src/lib.rs","line_start":7,"column_start":3,"is_primary":true}],"children":[]}}'
    exit 7
    ;;
esac
"#,
    )?;
    let mut permissions = fs::metadata(&fake_cargo)?.permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(&fake_cargo, permissions)?;
    let cwd = root.to_str().ok_or("fixture path is not UTF-8")?;

    let spec = command_for(&invocation(
        &root,
        &[
            "cargo",
            "install",
            "--",
            "--path",
            "local-package",
            "--locked",
        ],
    )?)?;
    assert_eq!(spec.cwd(), Some(package.as_path()));
    assert_eq!(spec.arguments().len(), 6);
    assert_eq!(
        spec.arguments(),
        &[
            OsString::from("install"),
            OsString::from("--quiet"),
            OsString::from("--message-format=json-diagnostic-rendered-ansi"),
            OsString::from("--path"),
            package.as_os_str().to_os_string(),
            OsString::from("--locked")
        ]
    );

    let output = run_distill(
        &[
            "--cwd",
            cwd,
            "cargo",
            "install",
            "--",
            "--path",
            "local-package",
            "--locked",
        ],
        &bin,
    )?;
    assert!(output.status.success());

    let failed = run_distill(
        &[
            "--cwd",
            cwd,
            "cargo",
            "install",
            "--",
            "--path",
            "local-package",
            "--locked",
            "--fail-install",
        ],
        &bin,
    )?;
    assert_eq!(failed.status.code(), Some(7));
    let stdout = String::from_utf8(failed.stdout)?;
    assert!(stdout.contains("class=compile owner=child"));
    assert!(stdout.contains("E0599"));
    assert!(stdout.contains("missing function"));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn cargo_install_without_local_path_needs_no_manifest() -> TestResult {
    let root = fixture("cargo-install-registry")?;
    let spec = command_for(&invocation(&root, &["cargo", "install", "ripgrep"])?)?;

    assert_eq!(spec.cwd(), Some(root.as_path()));
    assert_eq!(spec.arguments().len(), 4);
    assert_eq!(
        spec.arguments(),
        &[
            OsString::from("install"),
            OsString::from("--quiet"),
            OsString::from("--message-format=json-diagnostic-rendered-ansi"),
            OsString::from("ripgrep")
        ]
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn cargo_install_rejects_directory_without_manifest() -> TestResult {
    let root = fixture("cargo-install-invalid-path")?;
    let empty = root.join("empty");
    fs::create_dir(&empty)?;
    let error = match command_for(&invocation(
        &root,
        &["cargo", "install", "--", "--path", "empty"],
    )?) {
        Ok(_spec) => return Err(io::Error::other("invalid Cargo install path should fail").into()),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        CommandBuildError::Discovery(DiscoveryError::InvalidExplicit {
            tool: distill::Tool::Cargo,
            action: distill::Action::Install,
            ..
        })
    ));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn cargo_install_rejects_empty_local_path() -> TestResult {
    let root = fixture("cargo-install-empty-path")?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )?;
    let error = match command_for(&invocation(&root, &["cargo", "install", "--", "--path="])?) {
        Ok(_spec) => return Err(io::Error::other("empty Cargo install path should fail").into()),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        CommandBuildError::Discovery(DiscoveryError::InvalidExplicit {
            tool: distill::Tool::Cargo,
            action: distill::Action::Install,
            ..
        })
    ));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn explicit_xcode_project_suppresses_auto_selection() -> TestResult {
    let root = fixture("xcode")?;
    let project = root.join("Demo.xcodeproj");
    fs::create_dir(&project)?;

    let spec = command_for(&invocation(
        &root,
        &["xcode", "build", "--", "-project", "Demo.xcodeproj"],
    )?)?;
    assert_eq!(spec.cwd(), Some(root.as_path()));
    assert_eq!(spec.arguments().first(), Some(&OsString::from("build")));
    assert!(spec.arguments().contains(&OsString::from("-project")));
    assert!(spec.arguments().contains(&OsString::from("-quiet")));
    assert_eq!(
        spec.arguments()
            .iter()
            .filter(|argument| *argument == &OsString::from("-project"))
            .count(),
        1
    );
    assert!(spec.arguments().contains(&project.as_os_str().to_owned()));
    drop(fs::remove_dir_all(root));
    Ok(())
}

#[test]
fn inferred_xcode_project_is_injected_and_sets_project_root() -> TestResult {
    let root = fixture("xcode-inferred")?;
    let project = root.join("Demo.xcodeproj");
    let nested = root.join("Sources");
    fs::create_dir(&project)?;
    fs::create_dir(&nested)?;

    let spec = command_for(&invocation(&nested, &["xcode", "build"])?)?;
    assert_eq!(spec.cwd(), Some(root.as_path()));
    assert_eq!(spec.arguments().first(), Some(&OsString::from("build")));
    assert!(spec.arguments().contains(&OsString::from("-project")));
    assert!(spec.arguments().contains(&project.as_os_str().to_owned()));
    assert!(spec.arguments().contains(&OsString::from("-quiet")));
    assert_eq!(
        spec.injected_options(),
        &[OsString::from("-project"), OsString::from("-quiet")]
    );
    drop(fs::remove_dir_all(root));
    Ok(())
}

#[test]
fn swiftlint_without_a_package_uses_selected_directory() -> TestResult {
    let root = fixture("swiftlint")?;
    let spec = command_for(&invocation(
        &root,
        &["swift", "lint", "--", "--config", ".swiftlint.yml"],
    )?)?;
    assert_eq!(spec.cwd(), Some(root.as_path()));
    assert_eq!(
        spec.arguments(),
        &[
            OsString::from("lint"),
            OsString::from("--config"),
            OsString::from(".swiftlint.yml")
        ]
    );
    drop(fs::remove_dir_all(root));
    Ok(())
}

#[test]
fn multiple_ancestor_manifests_are_rejected() -> TestResult {
    let root = fixture("ambiguous")?;
    let nested = root.join("nested");
    fs::create_dir(&nested)?;
    for directory in [&root, &nested] {
        fs::write(
            directory.join("Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        )?;
    }

    let error = match command_for(&invocation(&nested, &["cargo", "build"])?) {
        Ok(_spec) => return Err(io::Error::other("ambiguous roots should fail").into()),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        CommandBuildError::Discovery(DiscoveryError::Ambiguous {
            tool: distill::Tool::Cargo,
            action: distill::Action::Build,
            ..
        })
    ));
    drop(fs::remove_dir_all(root));
    Ok(())
}

#[test]
fn plan_resolves_filesystem_intent_without_child_metadata() -> TestResult {
    let root = fixture("plan")?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )?;
    let invocation = invocation(
        &root,
        &[
            "--plan",
            "cargo",
            "clippy",
            "--",
            "--manifest-path",
            "Cargo.toml",
        ],
    )?;
    assert_eq!(invocation.tool(), distill::Tool::Cargo);
    assert_eq!(invocation.action(), distill::Action::Clippy);
    let spec = command_for(&invocation)?;
    assert_eq!(spec.cwd(), Some(root.as_path()));
    drop(fs::remove_dir_all(root));
    Ok(())
}

#[test]
fn root_kind_is_exposed_for_explicit_xcode_projects() -> TestResult {
    let root = fixture("kind")?;
    let project = root.join("Demo.xcodeproj");
    fs::create_dir(&project)?;
    let invocation = invocation(
        &root,
        &["xcode", "list", "--", "-project", "Demo.xcodeproj"],
    )?;
    let discovery = distill::discover(&invocation)?;
    assert_eq!(discovery.kind(), RootKind::XcodeProject);
    assert!(discovery.is_explicit());
    drop(fs::remove_dir_all(root));
    Ok(())
}
#[test]
fn rejects_invalid_swift_explicit_path_shapes() -> TestResult {
    let root = fixture("swift-paths")?;
    fs::write(root.join("Package.swift"), "// fixture package\n")?;
    for args in [
        ["swift", "build", "--", "--package-path", "Package.swift"],
        ["swift", "build", "--", "--manifest-path", "."],
    ] {
        let error = match command_for(&invocation(&root, &args)?) {
            Ok(_spec) => return Err(io::Error::other("invalid Swift path should fail").into()),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            CommandBuildError::Discovery(DiscoveryError::InvalidExplicit {
                tool: distill::Tool::Swift,
                action: distill::Action::Build,
                ..
            })
        ));
    }
    drop(fs::remove_dir_all(root));
    Ok(())
}
#[test]
fn gradle_summarizes_reports_from_explicit_project_dir() -> TestResult {
    let root = fixture("gradle-wrapper")?;
    let nested = root.join("app/src/test");
    fs::create_dir_all(&nested)?;
    let wrapper = root.join("gradlew");
    let trace = root.join("gradle-wrapper-args.txt");
    let project_dir = root.join("alternate-project");
    let report_dir = project_dir.join("app/build/test-results/testDebugUnitTest");
    fs::create_dir_all(&report_dir)?;
    fs::write(
        report_dir.join("TEST-example.xml"),
        r#"<testsuite tests="4" skipped="1" failures="1" errors="0"><testcase classname="example.Check" name="passes"/><testcase classname="example.Check" name="fails"><failure message="wanted 2 but got 1"/></testcase><testcase classname="example.Check" name="ignored"><skipped/></testcase><testcase classname="example.Check" name="alsoPasses"/></testsuite>"#,
    )?;
    fs::write(
        &wrapper,
        r#"#!/bin/sh
printf 'cwd=%s\n' "$PWD" > "$DISTILL_GRADLE_TRACE"
for arg in "$@"; do printf 'arg=%s\n' "$arg" >> "$DISTILL_GRADLE_TRACE"; done
printf '%s\n' '> Task :app:testDebugUnitTest FAILED'
printf '%s\n' 'FAILURE: Build failed with an exception.'
printf '%s\n' '* What went wrong:'
printf '%s\n' "Execution failed for task ':app:testDebugUnitTest'."
printf '%s\n' '> There were failing tests.'
printf '%s\n' '* Try:'
printf '%s\n' 'BUILD FAILED in 1s'
exit 7
"#,
    )?;
    let mut permissions = fs::metadata(&wrapper)?.permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(&wrapper, permissions)?;
    let bin = root.join("empty-bin");
    fs::create_dir(&bin)?;
    let cwd = nested.to_str().ok_or("nested path is not UTF-8")?;
    let trace_path = trace.to_str().ok_or("trace path is not UTF-8")?;
    let output = Command::new(env!("CARGO_BIN_EXE_distill"))
        .args([
            "--cwd",
            cwd,
            "gradle",
            "clean",
            "-p",
            "alternate-project",
            "test",
            "--tests",
            "example.Check",
        ])
        .env("PATH", &bin)
        .env("DISTILL_GRADLE_TRACE", trace_path)
        .output()?;

    assert_eq!(
        output.status.code(),
        Some(7),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)?;
    assert!(stdout.contains("TEST: executed=3 passed=2 failed=1 skipped=1"));
    assert!(
        stdout.contains(
            "TEST: failed :app:testDebugUnitTest example.Check.fails: wanted 2 but got 1"
        )
    );
    assert!(
        stdout
            .contains("DIAG: Gradle task :app:testDebugUnitTest failed: There were failing tests.")
    );
    assert!(stdout.contains("class=test"));
    assert_eq!(
        fs::read_to_string(&trace)?,
        format!(
            "cwd={}\narg=clean\narg=-p\narg=alternate-project\narg=test\narg=--tests\narg=example.Check\n",
            root.display()
        )
    );

    fs::remove_file(&trace)?;
    let plan = Command::new(env!("CARGO_BIN_EXE_distill"))
        .args(["--cwd", cwd, "--plan", "gradle", "help"])
        .env("PATH", &bin)
        .env("DISTILL_GRADLE_TRACE", trace_path)
        .output()?;
    assert!(plan.status.success());
    let plan_stdout = String::from_utf8(plan.stdout)?;
    assert!(plan_stdout.contains("program=gradlew"));
    assert!(!plan_stdout.contains(root.to_str().ok_or("root path is not UTF-8")?));
    assert!(!plan_stdout.contains("TEST:"));
    assert!(!trace.exists());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one fake Node fixture covers batch, TAP, and fallback behavior end to end"
)]
fn node_checks_and_tests_use_the_working_directory_and_propagate_failures() -> TestResult<()> {
    let root = fixture("node-adapter")?;
    let bin = root.join("bin");
    fs::create_dir(&bin)?;
    let trace = root.join("node-checks.txt");
    let node = bin.join("node");
    fs::write(
        &node,
        format!(
            r#"#!/bin/sh
[ "$PWD" = "{}" ] || exit 40
case "$1" in
    --check)
        [ "$#" -eq 2 ] || exit 41
        printf '%s\n' "$2" >> "{}"
        case "$2" in
            web-extension/background.js) exit 0 ;;
            fail.js)
                printf 'SyntaxError: intentional failure for %s\n' "$2" >&2
                exit 23
                ;;
            second-fail.js)
                printf 'SyntaxError: intentional failure for %s\n' "$2" >&2
                exit 21
                ;;
            *) exit 42 ;;
        esac
        ;;
    --test)
        if [ "$#" -ne 4 ] || [ "$2" != "--test-reporter=tap" ] || [ "$4" != "second.test.js" ]; then
            printf 'bad node test argv: %s\n' "$*" >&2
            exit 43
        fi
        case "$3" in
            first.test.js)
                /bin/cat <<'TAP'
TAP version 13
ok 1 - first test
ok 2 - second test
1..2
# tests 2
# suites 0
# pass 2
# fail 0
# cancelled 0
# skipped 0
# todo 0
# duration_ms 0.5
TAP
                exit 0
                ;;
            fail.test.js)
                /bin/cat <<'TAP'
TAP version 13
ok 1 - passing fixture
not ok 2 - known failing fixture
  ---
  duration_ms: 4.411917
  type: 'test'
  error: |-
    Expected values to be strictly equal:

    1 !== 2
  ...
ok 3 - skipped fixture # SKIP observing TAP output
1..3
# tests 3
# suites 0
# pass 1
# fail 1
# cancelled 0
# skipped 1
# todo 0
# duration_ms 961.682333
TAP
                exit 23
                ;;
            incomplete.test.js)
                /bin/cat <<'TAP'
TAP version 13
not ok 1 - incomplete TAP
  ---
  error: 'failure detail remains in fallback'
  ...
TAP
                exit 23
                ;;
            *) exit 43 ;;
        esac
        ;;
    *) exit 44 ;;
esac
"#,
            root.display(),
            trace.display()
        ),
    )?;
    let mut permissions = fs::metadata(&node)?.permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(&node, permissions)?;

    let cwd = root.to_str().ok_or("fixture not UTF-8")?;
    let check = run_distill(
        &["--cwd", cwd, "node", "check", "web-extension/background.js"],
        &bin,
    )?;
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    let check_stdout = String::from_utf8_lossy(&check.stdout);
    assert!(check_stdout.contains("RESULT: node check: succeeded"));
    let batch_log = root.join("node-check-batch.log");
    let batch_log_path = batch_log.to_str().ok_or("log path not UTF-8")?;
    let batch = run_distill(
        &[
            "--cwd",
            cwd,
            "--save-log",
            batch_log_path,
            "node",
            "check",
            "web-extension/background.js",
            "fail.js",
            "second-fail.js",
        ],
        &bin,
    )?;
    assert!(!batch.status.success());
    let batch_stdout = String::from_utf8_lossy(&batch.stdout);
    assert!(
        batch_stdout.contains("RESULT: node check: failed"),
        "{batch_stdout}"
    );
    assert!(
        batch_stdout.contains("class=lint"),
        "unexpected batch output: {batch_stdout}"
    );
    assert!(batch_stdout.contains("owner=child"));
    assert!(batch_stdout.contains("SyntaxError: intentional failure for fail.js"));
    assert!(batch_stdout.contains("SyntaxError: intentional failure for second-fail.js"));
    let saved_batch_log = fs::read_to_string(&batch_log)?;
    assert!(saved_batch_log.contains("SyntaxError: intentional failure for fail.js"));
    assert!(saved_batch_log.contains("SyntaxError: intentional failure for second-fail.js"));
    assert_eq!(
        fs::read_to_string(&trace)?,
        "web-extension/background.js\nweb-extension/background.js\nfail.js\nsecond-fail.js\n"
    );

    let test = run_distill(
        &[
            "--cwd",
            cwd,
            "node",
            "test",
            "first.test.js",
            "second.test.js",
        ],
        &bin,
    )?;
    assert!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stdout)
    );
    let test_stdout = String::from_utf8_lossy(&test.stdout);
    assert!(test_stdout.contains("RESULT: node test: succeeded"));
    assert!(
        test_stdout.contains("TEST: executed=2 passed=2 failed=0 skipped=0"),
        "{test_stdout}"
    );

    let failed = run_distill(&["--cwd", cwd, "node", "check", "fail.js"], &bin)?;
    let failed_stdout = String::from_utf8_lossy(&failed.stdout);
    assert!(failed_stdout.contains("RESULT: node check: failed"));
    assert!(failed_stdout.contains("class=lint"));
    assert!(failed_stdout.contains("owner=child"));
    assert_eq!(
        failed.status.code(),
        Some(23),
        "{}\n{}",
        String::from_utf8_lossy(&failed.stdout),
        String::from_utf8_lossy(&failed.stderr)
    );
    let failed_test = run_distill(
        &[
            "--cwd",
            cwd,
            "node",
            "test",
            "fail.test.js",
            "second.test.js",
        ],
        &bin,
    )?;
    let failed_test_stdout = String::from_utf8_lossy(&failed_test.stdout);
    assert!(failed_test_stdout.contains("RESULT: node test: failed"));
    assert!(failed_test_stdout.contains("TEST: executed=3 passed=1 failed=1 skipped=1"));
    assert!(failed_test_stdout.contains("TEST: failed known failing fixture"));
    assert!(failed_test_stdout.contains("Expected values to be strictly equal: 1 !== 2"));
    assert!(failed_test_stdout.contains("class=test"));
    assert!(failed_test_stdout.contains("owner=child"));
    assert_eq!(failed_test.status.code(), Some(23));

    let incomplete_test = run_distill(
        &[
            "--cwd",
            cwd,
            "node",
            "test",
            "incomplete.test.js",
            "second.test.js",
        ],
        &bin,
    )?;
    let incomplete_stdout = String::from_utf8_lossy(&incomplete_test.stdout);
    assert!(
        incomplete_stdout.contains("FALLBACK: stdout: not ok 1 - incomplete TAP"),
        "{incomplete_stdout}"
    );
    assert!(incomplete_stdout.contains("failure detail remains in fallback"));
    assert!(!incomplete_stdout.contains("TEST: executed="));
    assert_eq!(incomplete_test.status.code(), Some(23));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn gradle_requires_a_project_wrapper() -> TestResult {
    let root = fixture("gradle-missing-wrapper")?;
    let invocation = invocation(&root, &["gradle", "build"])?;
    let error = distill::command::command_for(&invocation).expect_err("wrapper is required");

    assert!(
        error.to_string().starts_with("no gradle run root found"),
        "unexpected error: {error}"
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn gradle_kotlin_compile_failure_surfaces_compiler_error_without_save_log() -> TestResult {
    let root = fixture("gradle-kotlin-compile-failure")?;
    let kotlin_file = root.join("app/src/main/kotlin/com/example/MainActivity.kt");
    fs::create_dir_all(kotlin_file.parent().expect("kotlin file parent"))?;
    fs::write(&kotlin_file, "package com.example\nclass MainActivity {}\n")?;
    let wrapper = root.join("gradlew");
    let kotlin_path = kotlin_file
        .to_str()
        .ok_or("kotlin path is not UTF-8")?
        .to_owned();
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\n\
             printf '%s\\n' '> Task :app:compileReleaseKotlin FAILED'\n\
             printf '%s\\n' \"e: file://{kotlin_path}:90:28 Unresolved reference 'DONT_KILL_INSTANCE'.\"\n\
             printf '%s\\n' 'FAILURE: Build failed with an exception.'\n\
             printf '%s\\n' '* What went wrong:'\n\
             printf '%s\\n' \"Execution failed for task ':app:compileReleaseKotlin'.\"\n\
             printf '%s\\n' '> Compilation error. See log for more details'\n\
             printf '%s\\n' '* Try:'\n\
             printf '%s\\n' 'BUILD FAILED in 2s'\n\
             exit 1\n"
        ),
    )?;
    let mut permissions = fs::metadata(&wrapper)?.permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(&wrapper, permissions)?;
    let bin = root.join("empty-bin");
    fs::create_dir(&bin)?;

    let output = Command::new(env!("CARGO_BIN_EXE_distill"))
        .args([
            "--cwd",
            root.to_str().expect("root is UTF-8"),
            "gradle",
            ":app:compileReleaseKotlin",
        ])
        .env("PATH", &bin)
        .output()?;

    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)?;
    assert!(
        stdout.contains(
            "DIAG: app/src/main/kotlin/com/example/MainActivity.kt: error:90: Unresolved reference 'DONT_KILL_INSTANCE'."
        ),
        "stdout={stdout}"
    );
    assert!(
        stdout.contains("DIAG: Gradle task :app:compileReleaseKotlin failed: Compilation error. See log for more details"),
        "stdout={stdout}"
    );
    assert!(!stdout.contains("file://"), "stdout={stdout}");
    fs::remove_dir_all(root)?;
    Ok(())
}
