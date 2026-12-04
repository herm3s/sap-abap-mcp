# Contributing to `sap-abap-mcp`

Thank you for your interest in contributing! This project is MIT-licensed and welcomes bug fixes, tests, documentation improvements, and new ADT/ATC/Transport capabilities that respect clean-room and security guidelines.

## Clean-Room & Sanitization Rules

Before opening a pull request, ensure your contribution strictly follows these rules:

1. **No SAP proprietary files:**
   - Never commit or attach SAP NetWeaver RFC SDK binaries, headers, or libraries (`sapnwrfc.dll`, `libsapnwrfc.so`, `libsapnwrfc.dylib`, `sapnwrfc.h`, ICU DLLs/shared objects, etc.).
   - Keep RFC integration strictly limited to runtime dynamic loading (`libloading`) against documented C ABI signatures.
2. **No secrets or internal environment data:**
   - Never commit `.env` files, passwords, API tokens, client certificates, or `systems.json` files.
   - Never include real internal hostnames, IP addresses, company names, SAP usernames, custom package names, custom ABAP object names, or transport numbers in code, tests, fixtures, comments, or documentation.
   - Always use generic placeholders such as `sap-host.example.com`, `DEVELOPER`, `ZMY_PROGRAM`, `ZMY_CLASS`, and `DEVK900001`.
3. **Offline-first tests:**
   - Unit and integration tests must run offline without requiring a live SAP system or proprietary RFC SDK binaries (use `wiremock` or mock implementations of `AdtTransport`).

## Development Setup

### Prerequisites

- Rust stable toolchain (`rustup toolchain install stable`) with `rustfmt` and `clippy`
- No SAP NW RFC SDK is required to build or run the test suite

### Useful Commands

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Pull Request Checklist

- [ ] Code is formatted with `cargo fmt --all`
- [ ] `cargo clippy --all-targets -- -D warnings` passes with zero warnings
- [ ] `cargo test` passes with all new/updated tests included
- [ ] Safety guardrails (`--readonly`, `--write-packages`, `--require-transport`, SAP standard namespace protection) remain intact for any write or activation changes
- [ ] Diff contains no secrets, `.env` files, proprietary SAP SDK binaries, or real internal SAP identifiers
- [ ] Documentation (`README.md`, CLI help, or comments) is updated if flags, tools, or behavior changed
