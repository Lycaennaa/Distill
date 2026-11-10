# distill

`distill` produces compact, deterministic digests while wrapping Xcode, Swift, SwiftLint, Cargo, Gradle, and Node.js check/test commands. It runs on macOS, x86_64 Linux, and Windows x64.

Running the tool removes everything that was generated leaving left useful things like "build success" or "build fail" or "10 tests run, 8 pass, 2 failed, 0 skipped". Anything that isn't a success will tell you the errors and other issues. If you need to know what happened, Distill has a save log argument.

## Install

Download [GitHub Releases](https://github.com/lycaennaa/distill/releases): `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, and the x64 Windows `.exe`. macOS and Linux assets are `.tar.gz` archives; download the matching archive and put `distill` on your `PATH`. The macOS binaries are unsigned; see [Gatekeeper guidance](docs/releases.md).

Install from the repository's default branch:

```sh
cargo install --git https://github.com/lycaennaa/distill --locked
```

Pin to a release tag (replace `v1.0.0` with the desired version):

```sh
cargo install --git https://github.com/lycaennaa/distill --tag v1.0.0 --locked
```

Or install this checkout from source:

```sh
cargo install --path . --locked
```

Building from source requires Rust 1.94+.

## Quick start

```text
distill xcode build|test|list
distill swift build|test|lint
distill cargo build|check|run|test|fmt|package|install|clippy|xtask
distill node check <FILE...>
distill node test <FILE...>
distill gradle <TASK> [ARG...]
```

Examples:
```sh
distill swift build
distill cargo check --all-targets
distill cargo run -- --help
distill cargo test --all-targets
distill cargo install --path . --locked
distill xcode build --scheme Demo
distill gradle :app:assembleDebug
```

See [Usage](docs/usage.md) for command options, discovery, and action-specific behavior.

## Documentation

- [Usage](docs/usage.md)
- [Output contract](docs/output.md)
- [Privacy and saved logs](PRIVACY.md)
- [Release process](docs/releases.md)
- [Changelog](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)
- [License](LICENSE)
- [Security](SECURITY.md)
- [Support](SUPPORT.md)

If Distill has been useful, consider [giving it a star on GitHub](https://github.com/lycaennaa/distill)—it helps others find the project.
