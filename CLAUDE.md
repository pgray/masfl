# CLAUDE.md

## Project Overview

masfl ("macOS auto swap for linux") - a systemd service that monitors memory pressure and dynamically manages swap files on Linux, similar to how macOS handles swap automatically.

## Tech Stack

- Rust (edition 2024)
- Dependencies: clap (CLI), log + env_logger (logging), nix (unix syscalls)
- Systemd service (`masfl.service`)

## Build & Development

```
make ready    # fmt, lint (fmt-check + clippy), test - run before committing
make build    # cargo build
make release  # cargo build --release
make          # list all targets
```

## Key Commands

- `cargo run -- --help` — show CLI options
- `cargo run -- --dry-run` — run without making swap changes (safe for dev)
- `make install` — install binary to /usr/local/bin + systemd service (requires sudo)

## Project Structure

- `src/main.rs` — single-file daemon: CLI parsing, /proc readers, swap file lifecycle, signal handling
- `masfl.service` — systemd unit file
- `.github/workflows/ci.yml` — CI: check, fmt, clippy, test
- `.github/workflows/release.yml` — release: cross-compiled musl binaries (x86_64 + aarch64)

## Code Conventions

- Rust 2024 edition — use let chains (`if let ... && let ...`) for collapsible conditionals
- Use `io::Error::other()` not `io::Error::new(io::ErrorKind::Other, ...)`
- Clippy runs with `-D warnings` — all warnings are errors
- No config file yet — all configuration via CLI flags
