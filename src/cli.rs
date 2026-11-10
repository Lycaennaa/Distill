use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser, Subcommand};
mod post_action;
use post_action::normalize_post_action;
pub use post_action::{PostAction, PostActionKind, RuntimeMode};

/// Strict top-level command parser. Clap supplies generated help and version output.
#[derive(Debug, Parser)]
#[command(
    name = "distill",
    version,
    about = "Build digests",
    after_help = "Example: distill --plan swift build",
    arg_required_else_help = true,
    disable_help_subcommand = true
)]
struct Cli {
    #[command(flatten)]
    options: CliOptions,

    #[command(subcommand)]
    command: ToolCommand,
}

#[derive(Debug, Clone, Args)]
struct ActionArgs {
    /// Forward arguments to the selected tool.
    #[arg(value_name = "ARG", allow_hyphen_values = true)]
    forwarded: Vec<OsString>,
}

#[derive(Debug, Clone, Args)]
struct CargoActionArgs {
    /// Use the host's nightly Rust toolchain.
    #[arg(long)]
    nightly: bool,

    #[command(flatten)]
    action: ActionArgs,
}
#[derive(Debug, Clone, Args)]
struct GradleArgs {
    #[arg(value_name = "TASK")]
    task: OsString,

    #[arg(value_name = "ARG", allow_hyphen_values = true)]
    forwarded: Vec<OsString>,
}

#[derive(Debug, Clone, Subcommand)]
enum ToolCommand {
    /// Run Xcode.
    #[command(
        subcommand,
        after_help = "Xcode build options:\n  --open    Launch the built app\n  --mv      Move to /Applications\n  --omv     Move to /Applications and launch\n  --wait    Wait for app exit; requires --open or --omv\n  --stream  Stream app output to stderr; implies --wait"
    )]
    Xcode(XcodeCommand),
    /// Run Swift.
    #[command(subcommand)]
    Swift(SwiftCommand),
    /// Run Cargo.
    #[command(subcommand)]
    Cargo(CargoCommand),
    /// Run Node.js syntax checks and tests.
    #[command(subcommand)]
    Node(NodeCommand),

    /// Run a Gradle wrapper.
    Gradle(GradleArgs),
}

#[derive(Debug, Clone, Subcommand)]
enum XcodeCommand {
    #[command(
        after_help = "Xcode build options:\n  --open    Launch the built app\n  --mv      Move to /Applications\n  --omv     Move to /Applications and launch\n  --wait    Wait for app exit; requires --open or --omv\n  --stream  Stream app output to stderr; implies --wait"
    )]
    Build(ActionArgs),
    Test(ActionArgs),
    /// List Xcode metadata.
    List(ActionArgs),
}

#[derive(Debug, Clone, Subcommand)]
enum SwiftCommand {
    Build(ActionArgs),
    Test(ActionArgs),
    Lint(ActionArgs),
}
#[derive(Debug, Clone, Subcommand)]
enum NodeCommand {
    /// Check JavaScript syntax.
    Check(NodeCheckArgs),
    /// Run Node's test runner.
    Test(ActionArgs),
}

#[derive(Debug, Clone, Args)]
struct NodeCheckArgs {
    #[arg(value_name = "FILE", num_args = 1.., required = true)]
    files: Vec<OsString>,
}

#[derive(Debug, Clone, Subcommand)]
enum CargoCommand {
    Build(CargoActionArgs),
    Check(CargoActionArgs),
    Run(CargoActionArgs),
    Test(CargoActionArgs),
    Fmt(CargoActionArgs),
    Package(CargoActionArgs),
    Install(CargoActionArgs),
    Clippy(CargoActionArgs),
    Xtask(CargoActionArgs),
}

/// Non-action wrapper settings retained by the validated invocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WrapperOptions {
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) timeout: Option<Duration>,
    pub(crate) save_log: Option<PathBuf>,
    pub(crate) plan: bool,
}

/// Raw wrapper flags parsed before they are normalized into `PostAction`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Clap represents each independent flag before normalization"
)]
#[derive(Debug, Clone, Default, Args, PartialEq, Eq)]
struct CliOptions {
    /// Set discovery directory.
    #[arg(long, global = true, value_name = "PATH")]
    cwd: Option<PathBuf>,

    /// Deadline (ms/s/m/h).
    #[arg(long, global = true, value_name = "DUR", value_parser = parse_duration)]
    timeout: Option<Duration>,

    /// Xcode build only: launch the built app.
    #[arg(long, global = true, hide = true)]
    open: bool,

    /// Xcode-only: move to /Applications.
    #[arg(long, global = true, hide = true)]
    mv: bool,

    /// Xcode-only: move and launch.
    #[arg(long, global = true, hide = true)]
    omv: bool,

    /// Xcode build only: wait for app exit.
    #[arg(long, global = true, hide = true)]
    wait: bool,

    /// Xcode build only: stream app output to stderr; implies --wait.
    #[arg(long, global = true, hide = true)]
    stream: bool,

    /// Save sanitized log.
    #[arg(long, global = true, value_name = "PATH")]
    save_log: Option<PathBuf>,

    /// No tools; print plan.
    #[arg(long, global = true)]
    plan: bool,
}

/// Supported wrapped tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Xcode,
    Swift,
    Cargo,
    Node,

    Gradle,
}

impl std::fmt::Display for Tool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Node => "node",

            Self::Xcode => "xcode",
            Self::Swift => "swift",
            Self::Cargo => "cargo",
            Self::Gradle => "gradle",
        })
    }
}

/// Strict action set accepted by each tool.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Build,
    Test,
    List,
    Lint,
    Clippy,
    Fmt,
    Package,
    Install,
    Xtask,
    Run,
    Check,
}

impl std::fmt::Display for Action {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Check => "check",

            Self::Build => "build",
            Self::Test => "test",
            Self::List => "list",
            Self::Lint => "lint",
            Self::Clippy => "clippy",
            Self::Fmt => "fmt",
            Self::Package => "package",
            Self::Install => "install",
            Self::Xtask => "xtask",
            Self::Run => "run",
        })
    }
}

/// Parsed invocation with filesystem-only options and one validated post-action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub(crate) tool: Tool,
    pub(crate) action: Action,
    pub(crate) options: WrapperOptions,
    pub(crate) post_action: Option<PostAction>,
    pub(crate) node_test_file_start: Option<usize>,
    pub(crate) forwarded_args: Vec<OsString>,
    pub(crate) nightly: bool,
}

impl Invocation {
    #[must_use]
    pub const fn tool(&self) -> Tool {
        self.tool
    }

    #[must_use]
    pub const fn action(&self) -> Action {
        self.action
    }

    #[must_use]
    pub const fn timeout(&self) -> Option<Duration> {
        self.options.timeout
    }

    #[must_use]
    pub const fn is_plan(&self) -> bool {
        self.options.plan
    }

    #[must_use]
    pub(crate) const fn options(&self) -> &WrapperOptions {
        &self.options
    }

    #[must_use]
    pub const fn post_action(&self) -> Option<&PostAction> {
        self.post_action.as_ref()
    }

    #[must_use]
    pub fn forwarded_args(&self) -> &[OsString] {
        &self.forwarded_args
    }
    /// Resolve Gradle's project directory against the wrapper's working directory.
    #[must_use]
    pub fn gradle_project_root(&self, base: &Path) -> Option<PathBuf> {
        if self.tool != Tool::Gradle {
            return None;
        }
        crate::gradle::gradle_project_root(base, &self.forwarded_args)
    }

    #[must_use]
    pub fn waits_for_runtime(&self) -> bool {
        self.post_action
            .as_ref()
            .is_some_and(PostAction::waits_for_runtime)
    }

    #[must_use]
    pub fn save_log_path(&self) -> Option<&std::path::Path> {
        self.options.save_log.as_deref()
    }

    /// Return action label without exposing runtime argument values.
    #[must_use]
    pub const fn planned_post_action(&self) -> Option<&'static str> {
        match self.post_action.as_ref() {
            Some(action) => Some(action.label()),
            None => None,
        }
    }
}

/// Parse and semantically validate one command line.
///
/// # Errors
/// Returns a Clap error for invalid syntax or incompatible wrapper flags.
pub fn parse<I, T>(arguments: I) -> Result<Invocation, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let arguments: Vec<OsString> = arguments.into_iter().map(Into::into).collect();
    let node_test_file_tail_len = node_test_file_tail_len(&arguments);
    let (cli, cargo_run_child_arguments) =
        if let Some((cli, child_arguments)) = cargo_run_cli(&arguments) {
            (cli, Some(child_arguments))
        } else {
            (Cli::try_parse_from(arguments.iter().cloned())?, None)
        };
    let (tool, action, forwarded_args, nightly) = match cli.command {
        ToolCommand::Xcode(command) => match command {
            XcodeCommand::Build(args) => (Tool::Xcode, Action::Build, args.forwarded, false),
            XcodeCommand::Test(args) => (Tool::Xcode, Action::Test, args.forwarded, false),
            XcodeCommand::List(args) => (Tool::Xcode, Action::List, args.forwarded, false),
        },
        ToolCommand::Swift(command) => match command {
            SwiftCommand::Build(args) => (Tool::Swift, Action::Build, args.forwarded, false),
            SwiftCommand::Test(args) => (Tool::Swift, Action::Test, args.forwarded, false),
            SwiftCommand::Lint(args) => (Tool::Swift, Action::Lint, args.forwarded, false),
        },
        ToolCommand::Node(command) => match command {
            NodeCommand::Check(args) => (Tool::Node, Action::Check, args.files, false),
            NodeCommand::Test(args) => (Tool::Node, Action::Test, args.forwarded, false),
        },

        ToolCommand::Cargo(command) => {
            let (action, args) = match command {
                CargoCommand::Build(args) => (Action::Build, args),
                CargoCommand::Check(args) => (Action::Check, args),
                CargoCommand::Run(mut args) => {
                    if let Some(program_arguments) = cargo_run_child_arguments {
                        args.action.forwarded.push(OsString::from("--"));
                        args.action
                            .forwarded
                            .extend(program_arguments.iter().cloned());
                    }
                    (Action::Run, args)
                }
                CargoCommand::Test(args) => (Action::Test, args),
                CargoCommand::Fmt(args) => (Action::Fmt, args),
                CargoCommand::Package(args) => (Action::Package, args),
                CargoCommand::Install(args) => (Action::Install, args),
                CargoCommand::Clippy(args) => (Action::Clippy, args),
                CargoCommand::Xtask(args) => (Action::Xtask, args),
            };
            (Tool::Cargo, action, args.action.forwarded, args.nightly)
        }
        ToolCommand::Gradle(args) => {
            let mut forwarded = Vec::with_capacity(args.forwarded.len().saturating_add(1));
            forwarded.push(args.task);
            forwarded.extend(args.forwarded);
            (Tool::Gradle, Action::Run, forwarded, false)
        }
    };

    let post_action = normalize_post_action(tool, action, &cli.options)
        .map_err(|message| Cli::command().error(ErrorKind::ValueValidation, message))?;
    let options = WrapperOptions {
        cwd: cli.options.cwd,
        timeout: cli.options.timeout,
        save_log: cli.options.save_log,
        plan: cli.options.plan,
    };

    let node_test_file_start = if tool == Tool::Node && action == Action::Test {
        node_test_file_tail_len.and_then(|tail_len| forwarded_args.len().checked_sub(tail_len))
    } else {
        None
    };
    Ok(Invocation {
        tool,
        action,
        options,
        post_action,
        node_test_file_start,
        forwarded_args,
        nightly,
    })
}

/// Clap removes the child separator while parsing forwarded positional arguments.
fn node_test_file_tail_len(arguments: &[OsString]) -> Option<usize> {
    let command_start = arguments
        .iter()
        .zip(arguments.iter().skip(1))
        .position(|(tool, action)| {
            tool.to_str() == Some("node") && action.to_str() == Some("test")
        })?
        .saturating_add(2);
    let child_arguments = arguments.get(command_start..)?;
    let separator = child_arguments
        .iter()
        .position(|argument| argument.to_str() == Some("--"))?;
    Some(
        child_arguments
            .len()
            .saturating_sub(separator.saturating_add(1)),
    )
}

/// Split Cargo run's child arguments only after parsing confirms the top-level action.
fn cargo_run_cli(arguments: &[OsString]) -> Option<(Cli, &[OsString])> {
    let separator = arguments
        .iter()
        .position(|argument| argument.to_str() == Some("--"))?;
    let (before_separator, separator_and_program_arguments) =
        arguments.split_at_checked(separator)?;
    let (_, program_arguments) = separator_and_program_arguments.split_first()?;
    let cli = Cli::try_parse_from(before_separator.iter().cloned()).ok()?;
    let is_cargo_run = matches!(&cli.command, ToolCommand::Cargo(CargoCommand::Run(_)));
    is_cargo_run.then_some((cli, program_arguments))
}

/// Parse one whole-operation deadline.
///
/// # Errors
/// Returns an error when the value has an unsupported unit, is zero, or overflows.
pub fn parse_duration(raw: &str) -> Result<Duration, String> {
    let (number, multiplier) = if let Some(number) = raw.strip_suffix("ms") {
        (number, 1_u64)
    } else if let Some(number) = raw.strip_suffix('s') {
        (number, 1_000_u64)
    } else if let Some(number) = raw.strip_suffix('m') {
        (number, 60_000_u64)
    } else if let Some(number) = raw.strip_suffix('h') {
        (number, 3_600_000_u64)
    } else {
        return Err("duration must end in ms, s, m, or h".to_owned());
    };

    let value = number
        .parse::<u64>()
        .map_err(|_| "duration value must be a positive integer".to_owned())?;
    if value == 0 {
        return Err("duration value must be a positive integer".to_owned());
    }

    let milliseconds = value
        .checked_mul(multiplier)
        .ok_or_else(|| "duration is too large".to_owned())?;
    Ok(Duration::from_millis(milliseconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Invocation, clap::Error> {
        parse(std::iter::once("distill").chain(args.iter().copied()))
    }

    #[test]
    fn accepts_every_strict_action() {
        for args in [
            ["xcode", "build"].as_slice(),
            ["xcode", "test"].as_slice(),
            ["xcode", "list"].as_slice(),
            ["swift", "build"].as_slice(),
            ["swift", "test"].as_slice(),
            ["swift", "lint"].as_slice(),
            ["cargo", "build"].as_slice(),
            ["cargo", "test"].as_slice(),
            ["cargo", "fmt"].as_slice(),
            ["cargo", "package"].as_slice(),
            ["cargo", "install"].as_slice(),
            ["cargo", "clippy"].as_slice(),
            ["cargo", "xtask"].as_slice(),
            ["cargo", "check"].as_slice(),
            ["cargo", "run"].as_slice(),
        ] {
            assert!(parse_args(args).is_ok(), "args: {args:?}");
        }
    }

    #[test]
    fn cargo_xtask_forwards_task_arguments_and_nightly_selection() {
        let invocation =
            parse_args(&["cargo", "xtask", "--nightly", "ci", "--all"]).expect("valid invocation");

        assert_eq!(
            invocation.forwarded_args,
            ["ci", "--all"].map(OsString::from)
        );
        assert!(invocation.nightly);
    }

    #[test]
    fn cargo_xtask_arguments_resembling_cargo_run_are_not_split() {
        let invocation = parse_args(&["cargo", "xtask", "cargo", "run", "--", "task"])
            .expect("valid invocation");

        assert_eq!(invocation.action, Action::Xtask);
        assert_eq!(
            invocation.forwarded_args,
            ["cargo", "run", "--", "task"].map(OsString::from)
        );
    }

    #[test]
    fn cargo_run_bypasses_wrapper_flags_for_program_arguments() {
        let invocation = parse_args(&["cargo", "run", "--nightly", "--release", "--", "--version"])
            .expect("valid invocation");

        assert_eq!(invocation.action, Action::Run);
        assert!(invocation.nightly);
        assert_eq!(
            invocation.forwarded_args,
            [
                OsString::from("--release"),
                OsString::from("--"),
                OsString::from("--version")
            ]
        );
    }

    #[test]
    fn cargo_nightly_selects_toolchain_and_is_cargo_only() {
        let invocation = parse_args(&["cargo", "build", "--nightly"]).expect("valid invocation");

        assert!(invocation.nightly);
        let install = parse_args(&["cargo", "install", "--nightly", "--path", "."])
            .expect("nightly before Cargo options is recognized");
        assert!(install.nightly);
        assert_eq!(install.forwarded_args, ["--path", "."].map(OsString::from));
        assert!(
            !parse_args(&["cargo", "build"])
                .expect("valid invocation")
                .nightly
        );
        let swift = parse_args(&["swift", "build", "--nightly"])
            .expect("unrecognized tool options are forwarded");
        assert!(!swift.nightly);
        assert_eq!(swift.forwarded_args, [OsString::from("--nightly")]);
    }

    #[test]
    fn rejects_unknown_tools_and_actions() {
        assert!(parse_args(&["node", "build"]).is_err());
        assert!(parse_args(&["xcode", "deploy"]).is_err());
        assert!(parse_args(&["cargo", "deploy"]).is_err());
    }

    #[test]
    fn accepts_wrapper_flags_before_and_after_action() {
        let invocation = parse_args(&[
            "--cwd",
            "/tmp/project",
            "xcode",
            "build",
            "--timeout",
            "500ms",
            "--plan",
            "--",
            "-scheme",
            "Demo",
            "--cwd",
        ])
        .expect("valid invocation");

        assert_eq!(invocation.options.cwd, Some(PathBuf::from("/tmp/project")));
        assert_eq!(invocation.options.timeout, Some(Duration::from_millis(500)));
        assert!(invocation.options.plan);
        assert_eq!(invocation.forwarded_args.len(), 3);
        assert_eq!(invocation.forwarded_args[0], OsString::from("-scheme"));
        assert_eq!(invocation.forwarded_args[2], OsString::from("--cwd"));
    }

    #[test]
    fn forwards_tool_flags_without_separator() {
        let invocation = parse_args(&["cargo", "test", "--locked", "--offline", "--all-targets"])
            .expect("valid invocation");

        assert_eq!(
            invocation.forwarded_args,
            ["--locked", "--offline", "--all-targets"].map(OsString::from)
        );
    }

    #[test]
    fn parses_wrapper_flags_alongside_unseparated_tool_flags() {
        let invocation = parse_args(&["cargo", "test", "--timeout", "5m", "--all-targets"])
            .expect("valid invocation");

        assert_eq!(invocation.options.timeout, Some(Duration::from_secs(300)));
        assert_eq!(invocation.forwarded_args, [OsString::from("--all-targets")]);
    }

    #[test]
    fn rejects_invalid_post_action_combinations() {
        assert!(parse_args(&["xcode", "test", "--open"]).is_err());
        assert!(parse_args(&["swift", "build", "--mv"]).is_err());
        assert!(parse_args(&["swift", "build", "--open"]).is_err());
        assert!(parse_args(&["cargo", "build", "--open"]).is_err());
        assert!(parse_args(&["xcode", "build", "--wait"]).is_err());
        assert!(parse_args(&["xcode", "build", "--open"]).is_ok());
    }
    #[test]
    fn stream_implies_wait() {
        let invocation =
            parse_args(&["xcode", "build", "--open", "--stream"]).expect("valid invocation");
        assert!(invocation.waits_for_runtime());
    }

    #[test]
    fn duration_parser_accepts_documented_units() {
        assert_eq!(parse_duration("500ms"), Ok(Duration::from_millis(500)));
        assert_eq!(parse_duration("30s"), Ok(Duration::from_secs(30)));
        assert_eq!(parse_duration("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_duration("1h"), Ok(Duration::from_secs(3_600)));
    }

    #[test]
    fn duration_parser_rejects_zero_unknown_and_overflow() {
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("10").is_err());
        assert!(parse_duration("1d").is_err());
        assert!(parse_duration("18446744073709551615h").is_err());
    }

    #[test]
    fn generated_help_is_compact_and_has_example() {
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("Example: distill --plan swift build"));
        assert!(!help.contains("--open"));
        assert!(!help.contains("--mv"));
        assert!(!help.contains("--omv"));
        assert!(!help.contains("--run-args"));
        for args in [
            [
                "--plan",
                "swift",
                "build",
                "--",
                "--configuration",
                "release",
            ]
            .as_slice(),
            [
                "--timeout",
                "5m",
                "cargo",
                "clippy",
                "--",
                "--all-targets",
                "--all-features",
            ]
            .as_slice(),
            [
                "--save-log",
                "./build.log",
                "xcode",
                "build",
                "--",
                "--scheme",
                "Demo",
            ]
            .as_slice(),
            ["--open", "--stream", "xcode", "build"].as_slice(),
        ] {
            assert!(parse_args(args).is_ok(), "args: {args:?}");
        }
    }

    #[test]
    fn post_action_help_is_shown_at_xcode_and_build_levels() {
        let mut command = Cli::command();
        let xcode = command.find_subcommand_mut("xcode").expect("xcode help");
        let xcode_help = xcode.render_help().to_string();
        let xcode_build_help = xcode
            .find_subcommand_mut("build")
            .expect("xcode build help")
            .render_help()
            .to_string();
        let xcode_test_help = xcode
            .find_subcommand_mut("test")
            .expect("xcode test help")
            .render_help()
            .to_string();
        let swift_build_help = command
            .find_subcommand_mut("swift")
            .expect("swift help")
            .find_subcommand_mut("build")
            .expect("swift build help")
            .render_help()
            .to_string();
        let cargo_build_help = command
            .find_subcommand_mut("cargo")
            .expect("cargo help")
            .find_subcommand_mut("build")
            .expect("cargo build help")
            .render_help()
            .to_string();

        assert!(cargo_build_help.contains("--nightly"));
        assert!(!swift_build_help.contains("--nightly"));
        for option in ["--open", "--mv", "--omv", "--wait", "--stream"] {
            assert!(xcode_help.contains(option));
            assert!(xcode_build_help.contains(option));
            assert!(!xcode_test_help.contains(option));
            assert!(!swift_build_help.contains(option));
            assert!(!cargo_build_help.contains(option));
        }
    }

    #[test]
    fn nested_help_pages_stay_under_word_budget() {
        let mut command = Cli::command();
        for tool in command.get_subcommands_mut() {
            let tool_words = tool.render_help().to_string().split_whitespace().count();
            assert!(
                tool_words <= 70,
                "{} help has {tool_words} words",
                tool.get_name()
            );
            for action in tool.get_subcommands_mut() {
                let action_words = action.render_help().to_string().split_whitespace().count();
                assert!(
                    action_words <= 70,
                    "{} help has {action_words} words",
                    action.get_name()
                );
            }
        }
    }
    #[test]
    fn parses_node_check_and_test_commands() {
        let check = parse_args(&["node", "check", "web-extension/background.js"])
            .expect("valid Node check");
        assert_eq!(check.tool(), Tool::Node);
        assert_eq!(check.action(), Action::Check);
        assert_eq!(
            check.forwarded_args(),
            [OsString::from("web-extension/background.js")]
        );

        let test = parse_args(&[
            "node",
            "test",
            "web-extension/content.test.js",
            "web-extension/quality.test.js",
        ])
        .expect("valid Node test");
        assert_eq!(test.tool(), Tool::Node);
        assert_eq!(test.action(), Action::Test);
        assert_eq!(
            test.forwarded_args(),
            [
                OsString::from("web-extension/content.test.js"),
                OsString::from("web-extension/quality.test.js"),
            ]
        );
        let multiple_check = parse_args(&["--cwd", ".", "node", "check", "first.js", "second.js"])
            .expect("multiple Node check files");
        assert_eq!(
            multiple_check.forwarded_args(),
            [OsString::from("first.js"), OsString::from("second.js")]
        );
        let planned_multiple = parse_args(&[
            "--plan",
            "--cwd",
            ".",
            "node",
            "check",
            "first.js",
            "second.js",
        ])
        .expect("plan multiple Node check files");
        assert!(planned_multiple.is_plan());
        assert!(parse_args(&["node", "check"]).is_err());
    }
}
