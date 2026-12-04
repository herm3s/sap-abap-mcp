# Security Policy

## SAP NetWeaver RFC SDK Notice

SAP NetWeaver RFC SDK binaries (`sapnwrfc.dll` on Windows, `libsapnwrfc.so` on Linux, `libsapnwrfc.dylib` on macOS, and accompanying ICU libraries) are **proprietary software owned by SAP SE**.

- They are **NOT** bundled in this repository or in prebuilt GitHub Release binaries.
- They are loaded dynamically at runtime via `libloading` **only** when `--connection-type=rfc` (or `SAP_CONNECTION_TYPE=rfc`) is selected.
- Obtain the SAP NW RFC SDK directly from SAP through your licensed SAP Support Portal channel and manage its installation separately on your host.

## Secret & Credential Handling

- **Never commit `.env` files or credentials.** `.gitignore` excludes `.env` and `*.env`, but always verify `git status` before committing.
- Store environment files outside the repository (for example in a dedicated user-only directory with restricted permissions) and reference them via `--env-path` or `SAP_ENV_PATH`.
- Use dedicated least-privilege SAP service/technical users rather than personal administrator accounts.
- Avoid passing secrets directly on command lines in shared environments; prefer `--env-path` or protected environment variables.
- Prefer HTTPS (`https://...`) with valid TLS certificates for HTTP mode. Only use `--insecure` in isolated development/test networks with self-signed certificates, never in production landscapes.

## Recommended Safety Controls

This server provides built-in guardrails in `SafetyPolicy` (`src/config.rs`) that should be enabled according to environment sensitivity:

- **QAS / Production / Verification systems:**
  - Always pass `--readonly` so write and activation tools are disabled and never exposed to the MCP client.
  - Also pass **`--disable-sql`** on QAS/PRD or any system containing real personal, patient, financial, or HR data so AI clients cannot query sensitive database tables via `RunSqlQuery`. If SQL access is required on non-production systems, restrict tables with `--sql-allowed-tables` (e.g. `T000,DD02*,TSTC`) or `--sql-blocked-tables` (e.g. `PA0*,USR02`).
- **Development systems:**
  - Restrict target packages with `--write-packages` (default: `Z*,Y*,$TMP`). Narrow this further (for example `--write-packages=ZMYPROJ*,$TMP`) to prevent unintended edits to unrelated customer packages.
  - Keep `--require-transport=true` (the default) so transportable packages require an explicit transport request number.
  - Standard SAP objects outside customer namespaces (`Z*`, `Y*`, `/.../`) are always blocked from modification.
- **Optional `ENHO` Helper (`ZCL_ENH_SOURCE_RUN` & `--enable-enho-write`):**
  - Keep `--enable-enho-write` **off** (default) unless explicitly working on a DEV system with `ZCL_ENH_SOURCE_RUN` manually created in **`$TMP`** only.
  - Never transport `ZCL_ENH_SOURCE_RUN` to QAS or Production systems.
  - Both `--readonly` and standard `SafetyPolicy` (package allowlist, `Z*`/`Y*`/`/.../` namespace enforcement, required transport) still apply before any `EnhancementUpdate` runs.

## Reporting a Vulnerability

If you discover a security vulnerability (for example credential leakage in logs, bypass of `--readonly` / `--write-packages` / `--require-transport` / namespace checks, or unsafe FFI handling in the RFC layer):

1. **Do not** open a public GitHub issue with exploit details or sensitive traces.
2. Report it privately using **GitHub Security Advisories** ("Report a vulnerability" in the repository's **Security** tab), or contact the repository maintainer directly.
3. Include the affected version/commit, steps to reproduce, and potential impact. We will acknowledge receipt and work on a fix before public disclosure.
