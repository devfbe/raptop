# raptop — command runner recipes
# Run `just` to see all available recipes, or `just <recipe>` to execute one.

set dotenv-load := false

# Default: list available recipes
default:
    @just --list

# ─── Build ────────────────────────────────────────────────────────────

# Build in debug mode
build:
    cargo build

# Build in release mode (native target)
release:
    cargo build --release

# Needs the target installed and a `<target>-gcc` linker on PATH (the nix
# devshell provides both for x86_64).

# Build a fully static musl binary (default: this machine's architecture)
static target=(arch() + "-unknown-linux-musl"):
    CARGO_TARGET_{{ uppercase(replace(target, "-", "_")) }}_LINKER={{target}}-gcc \
        cargo build --release --target {{target}}
    @ls -lh target/{{target}}/release/raptop
    @file target/{{target}}/release/raptop

# ─── Run ──────────────────────────────────────────────────────────────

# Run raptop (debug)
run *ARGS:
    cargo run -- {{ARGS}}

# Run raptop (release)
run-release *ARGS:
    cargo run --release -- {{ARGS}}

# ─── Test ─────────────────────────────────────────────────────────────

# Run all tests with nextest
test:
    cargo nextest run --workspace

# Run tests matching a filter pattern
test-filter FILTER:
    cargo nextest run --workspace -E "test({{FILTER}})"

# Run only snapshot tests
test-snapshots:
    cargo nextest run --workspace -E "test(snapshot_)"

# Update all insta snapshots
snapshot-update:
    INSTA_UPDATE=always cargo nextest run --workspace -E "test(snapshot_)"

# Review pending insta snapshots interactively
snapshot-review:
    cargo insta review

# ─── Lint & Format ───────────────────────────────────────────────────

# Run clippy with warnings as errors
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Check formatting
fmt-check:
    cargo fmt --all -- --check

# Auto-format code
fmt:
    cargo fmt --all

# Run the doc tests
doctest:
    cargo test --doc --workspace

# Build the API docs, failing on any rustdoc warning
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# ─── Dev Tools ────────────────────────────────────────────────────────

# Fast type/borrow check (no codegen)
check-fast:
    cargo check --workspace

# Watch for changes and re-check continuously
watch:
    cargo watch -x 'check --workspace'

# Run bacon for TUI-based continuous checking
bacon:
    bacon clippy

# Expand macros for a given module
expand MODULE:
    cargo expand {{MODULE}}

# Time a collector refresh on this machine
bench:
    cargo run --release -p raptop-core --example refresh_bench

# Re-record docs/demo/raptop.gif (needs vhs, bubblewrap and python3, e.g.
# `nix shell nixpkgs#vhs nixpkgs#bubblewrap nixpkgs#python3`)
demo: release
    vhs docs/demo/demo.tape

# Write the man page and shell completions to target/assets
assets:
    mkdir -p target/assets/completions
    cargo run --quiet -- --generate-man > target/assets/raptop.1
    for shell in bash fish zsh; do cargo run --quiet -- --generate-completions $shell > target/assets/completions/raptop.$shell; done

# ─── Audit & Dependencies ────────────────────────────────────────────

# Check for known security vulnerabilities
audit:
    cargo audit

# Check for outdated dependencies
outdated:
    cargo outdated

# ─── Clean ────────────────────────────────────────────────────────────

# Remove build artifacts
clean:
    cargo clean

# ─── Convenience Aliases ─────────────────────────────────────────────

# Run the same checks as CI: fmt, clippy, tests, doc tests, docs
ci: fmt-check clippy test doctest doc
    @echo "All checks passed."

# Quick check (clippy only, no tests)
lint: clippy
