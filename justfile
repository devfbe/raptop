# raptop — command runner recipes
# Run `just` to see all available recipes, or `just <recipe>` to execute one.

set dotenv-load := false

musl_target := "x86_64-unknown-linux-musl"
musl_linker := "x86_64-unknown-linux-musl-gcc"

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

# Build a fully static musl binary
static:
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER={{musl_linker}} \
        cargo build --release --target {{musl_target}}
    @ls -lh target/{{musl_target}}/release/raptop
    @file target/{{musl_target}}/release/raptop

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
    cargo clippy --workspace -- -D warnings

# Check formatting
fmt-check:
    cargo fmt -- --check

# Auto-format code
fmt:
    cargo fmt

# Run all checks (clippy + fmt + test)
check: clippy fmt-check test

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

# Run clippy + test (full CI-like check)
ci: clippy test
    @echo "All checks passed."

# Quick check (clippy only, no tests)
lint: clippy
