# Rust Project

## Environment

This is a Rust project using a Nix flake-based dev environment. All tools are provided through `nix develop` / direnv.

## Available Tools

- `rustc`, `cargo`, `rust-analyzer`, `clippy` -- stable toolchain via rust-overlay
- `cargo-watch` -- run `cargo watch -x check` for continuous compilation
- `cargo-nextest` -- use `cargo nextest run` instead of `cargo test` for better output and parallelism
- `cargo-expand` -- use `cargo expand` to inspect macro expansions
- `cargo-audit` -- run `cargo audit` to check for known vulnerabilities in dependencies
- `cargo-outdated` -- run `cargo outdated` to check for outdated dependencies
- `bacon` -- run `bacon` for a TUI-based background code checker
- `lldb` -- debugger for Rust binaries

## Coding Standards

### General
- Target the latest stable Rust edition (2024 if available, otherwise 2021).
- Use `thiserror` for library error types, `anyhow` or `eyre` for application error types.
- Prefer returning `Result<T, E>` over panicking. Avoid `.unwrap()` in production code; use `.expect("reason")` only when invariants are truly guaranteed.
- Use `clippy` as the authority on idiomatic Rust. Run `cargo clippy -- -D warnings` and treat all warnings as errors.

### Naming
- Follow standard Rust naming conventions: `snake_case` for functions/variables, `CamelCase` for types/traits, `SCREAMING_SNAKE_CASE` for constants.
- Prefer descriptive names. Avoid single-letter variables except in closures and iterators.

### Structure
- Keep modules small and focused. One public type per module is a good guideline.
- Use `mod.rs` sparingly; prefer the `module_name.rs` + `module_name/` pattern.
- Public API surface should be minimal. Default to `pub(crate)` over `pub`.

### Error Handling
- Define domain-specific error enums with `#[derive(thiserror::Error)]`.
- Use `?` operator for propagation. Map errors with `.map_err()` or `.context()` (from anyhow/eyre).
- Never silently ignore errors. If you must ignore, use `let _ =` with a comment explaining why.

### Testing
- Use `cargo nextest run` for running tests.
- Place unit tests in `#[cfg(test)] mod tests` at the bottom of each file.
- Integration tests go in `tests/`.
- Use `#[should_panic]` sparingly; prefer `assert!(result.is_err())`.
- Name tests descriptively: `test_parse_valid_input_returns_ok`, not `test1`.

### Performance
- Prefer iterators and zero-copy patterns over collecting into intermediate allocations.
- Use `&str` over `String` in function signatures where possible.
- Prefer `Vec::with_capacity()` when size is known ahead of time.

### Documentation
- Add `///` doc comments to all public items.
- Include `# Examples` sections with runnable doctests for public functions.
- Use `//!` module-level docs to describe the purpose of each module.

### Dependencies
- Before adding a new dependency, check if the stdlib or an existing dep already covers the need.
- Prefer well-maintained crates with good documentation. Check `cargo audit` results.
- When looking up crate docs or API usage, use `context7` to search current documentation.

## Workflow Tips

- After making changes, run `cargo clippy -- -D warnings` to catch issues early.
- Use `cargo expand <module>` when debugging complex macros or derive implementations.
- For continuous feedback during development, run `bacon clippy` in a separate terminal.
