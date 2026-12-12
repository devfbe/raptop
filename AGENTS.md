# raptop — notes for contributors and coding agents

raptop is a Linux terminal system monitor written in Rust. The workspace has
three crates:

- `crates/raptop-core` — data collection (`/proc`, `/sys`, cgroup v2,
  container runtimes) and the serializable models. No UI code.
- `crates/raptop-tui` — the ratatui frontend: `App` (event loop, views,
  key handling), the collector thread, themes and one widget module per panel.
- `src/main.rs` — the `raptop` binary: command line, config loading, startup.

See `CONTRIBUTING.md` for setting up a development environment.

## Environment

The Nix flake provides everything (`nix develop`, or direnv with `use flake`):
the stable toolchain with clippy and rust-analyzer, `cargo-nextest`,
`cargo-insta`, `cargo-audit`, `cargo-outdated`, `cargo-expand`, `bacon`,
`just` and `lldb`. Without Nix, install a Rust toolchain of at least the
`rust-version` in `Cargo.toml` plus `cargo-nextest` and `cargo-insta`.

## The gate

Every commit must pass (this is what CI runs, `just ci` runs it locally):

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo test --doc --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

## Coding standards

### General
- Edition 2024; the minimum supported Rust version is the `rust-version` in
  `Cargo.toml` — do not use newer language or library features.
- `thiserror` for library error types, `anyhow` in the binary.
- Return `Result<T, E>` instead of panicking. No `.unwrap()` in production
  code; `.expect("reason")` only where the invariant is truly guaranteed.
- Clippy is the authority on idiomatic Rust; warnings are errors.
- raptop is Linux only. `raptop-core` refuses to compile elsewhere.

### Naming
- Standard Rust naming: `snake_case` functions and variables, `CamelCase`
  types and traits, `SCREAMING_SNAKE_CASE` constants.
- Descriptive names; single letters only in closures and iterators.

### Structure
- Keep modules small and focused.
- Prefer `module_name.rs` + `module_name/` over `mod.rs` for new modules.
- Keep the public API minimal: default to `pub(crate)`. The widget modules of
  `raptop-tui` are public only so the snapshot tests in `tests/` can reach
  them.

### Error handling
- Domain-specific error enums with `#[derive(thiserror::Error)]`.
- Propagate with `?`; add context with `.map_err()` or anyhow's `.context()`.
- Never ignore an error silently. If you must, write `let _ =` with a comment
  saying why.

### Safety
- Strings that come from the system (process names, command lines, mount
  points, container names, …) are attacker-controlled: they go through
  `raptop_core::sanitize` before they reach the terminal.
- Signals go through `send_signal_to` with a `ProcessIdentity`, never a bare
  PID, so a recycled PID is not signalled by mistake.

### Testing
- Bugs are fixed test-first: a failing test that reproduces the bug, then the
  fix.
- Unit tests live in `#[cfg(test)] mod tests` at the bottom of each file;
  integration and snapshot tests in `tests/`.
- Tests must not depend on the host: build `App` with `App::for_test` and a
  fixture snapshot, write files only into a `tempfile` directory, never into
  the real home or config directory.
- Rendering is covered by insta snapshots. Review changed snapshots with
  `cargo insta review` and commit them only when the change is intended.
- Prefer `assert!(result.is_err())` over `#[should_panic]`.
- Name tests by behaviour: `test_parse_valid_input_returns_ok`, not `test1`.

### Performance
- Prefer iterators and borrowing over intermediate allocations.
- `&str` over `String` in signatures where possible; `Vec::with_capacity()`
  when the size is known.
- `cargo run --release -p raptop-core --example refresh_bench` measures a
  collector refresh.

### Documentation
- `///` doc comments on all public items (`missing_docs` is on), `//!` module
  docs describing each module's purpose.
- `# Examples` with runnable doctests for public functions where they help.

### Dependencies
- Check whether the standard library or an existing dependency already covers
  the need before adding a crate.
- Prefer well-maintained, documented crates; `cargo audit` must stay clean.

### Supply chain
Nothing should ship that slipped in through a dependency. That covers crates,
GitHub Actions, CI tools (`NEXTEST_VERSION`, `CARGO_AUDIT_VERSION`,
`NIX_VERSION` in `ci.yml`) and the flake inputs.

- Avoid external dependencies as far as reasonably possible. Before adding
  one, say why the standard library, an existing dependency or a few lines of
  our own code are not enough.
- Workflows use only actions published by GitHub (`actions/*`); everything
  else is a plain `run:` step. Downloads in CI are pinned to a version and,
  where the project publishes no signature, to a checksum.
- Every bump gets a short code review of what changed, not only the
  changelog: for a crate, diff the old and new source in
  `~/.cargo/registry/src/` (including `build.rs` and proc macros); for an
  action, tool or flake input, read the diff between the two tags or revs.
  Look for network access, process spawning, file access outside the build,
  obfuscated or minified code and new transitive dependencies. Write what
  was reviewed into the commit message.

## Commits

Conventional commits (`fix(tui): …`, `feat(core): …`, `docs: …`), small and
logical, each passing the gate.
