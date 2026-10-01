# Contributing to raptop

Thanks for your interest in raptop! Bug reports, ideas and pull requests are
all welcome. For anything bigger than a small fix, please open an issue first
so we can agree on the approach.

Security problems are not reported as issues — see [SECURITY.md](SECURITY.md).

## Development setup

raptop builds and runs on Linux only.

### With Nix (recommended)

The flake provides the toolchain and every tool used below:

```bash
nix develop            # or, with direnv: echo "use flake" > .envrc && direnv allow
```

`.envrc` is ignored by git, so your direnv setup stays local.

### Without Nix

- Rust **1.88** or newer (the `rust-version` in `Cargo.toml`) with `rustfmt`
  and `clippy`, e.g. via [rustup](https://rustup.rs)
- [cargo-nextest](https://nexte.st): `cargo install --locked cargo-nextest`
- [cargo-insta](https://insta.rs): `cargo install --locked cargo-insta`
- optional: [just](https://just.systems), `cargo-audit`

## Building and running

```bash
cargo run                          # debug build
cargo run --release -- -t nord     # release build, with options
just                               # list the just recipes
```

## The gate

Every commit has to pass these checks — CI runs the same ones, and `just ci`
runs them all:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo test --doc --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

CI additionally builds with the minimum supported Rust version (1.88), runs
`cargo audit` and `nix flake check`.

## Tests

- **Bugs are fixed test-first**: write a test that reproduces the bug, watch it
  fail, then fix it.
- Unit tests go into a `#[cfg(test)] mod tests` at the bottom of the file;
  integration and snapshot tests into `crates/*/tests/`.
- Tests must not depend on the machine they run on. Build the app with
  `App::for_test` and a fixture snapshot rather than reading the real system,
  and write files only into a `tempfile` directory — never into the real home,
  config directory or `/tmp`.

### Snapshot tests

Rendering is covered by [insta](https://insta.rs) snapshots
(`crates/raptop-tui/tests/widget_snapshots.rs` and a few unit tests). When a
change alters what a widget draws, the test fails and insta writes the new
output next to the old one as a `.snap.new` file. Then:

```bash
cargo insta review                 # look at every diff, accept or reject it
# or: just snapshot-review
```

Accept a changed snapshot only when the new output is what you intended, and
commit the updated `.snap` files with the change. Never commit `.snap.new`
files.

## Performance

A collector refresh reads a few hundred files. To see how long one takes on
your machine:

```bash
cargo run --release -p raptop-core --example refresh_bench
```

## Demo recording

`docs/demo/raptop.gif` in the README is recorded with [VHS](https://github.com/charmbracelet/vhs)
from `docs/demo/demo.tape`: `just demo` (needs `vhs`, `bubblewrap` and
`python3`). raptop runs in a bubblewrap sandbox (`docs/demo/sandbox.sh`) with
its own PID namespace, a neutral hostname and user and an empty home, so the
recording shows a small demo workload instead of your own processes. Hardware
data (CPU, sensors, disks, network interfaces) still comes from your machine.

## Code style

- `rustfmt` (2024 style edition) and clippy without warnings.
- No `.unwrap()` in production code; `.expect("why this cannot fail")` only
  where the invariant really holds. Library errors use `thiserror`, the binary
  uses `anyhow`.
- Keep the public API small: `pub(crate)` unless something outside the crate
  needs it. Public items have doc comments.
- Strings that come from the system go through `raptop_core::sanitize`
  before they reach the terminal.

[AGENTS.md](AGENTS.md) has the complete guidelines (it doubles as the
instructions for coding assistants).

## Commits and pull requests

- Small, logical commits, each passing the gate.
- [Conventional commit](https://www.conventionalcommits.org) messages with a
  scope where it helps: `fix(tui): …`, `feat(core): …`, `docs: …`,
  `chore(deps): …`. Explain *why* in the body.
- User-visible changes get a line in [CHANGELOG.md](CHANGELOG.md); new keys,
  options or views also belong in the README and the in-app help
  (`crates/raptop-tui/src/widgets/help.rs`).
- Open the pull request against `main` and fill in the template.

## License

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE).
