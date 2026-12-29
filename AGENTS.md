# AGENTS.md

Repository instructions for `dsh-gitbash-win` (`AGPL-3.0-or-later`).

## Overview

Additive DeepSeek Harness (DSH) plugin that mounts Git for Windows `bash` as
an agent shell on Windows (`>=0.2.2-rc.1 <0.3.0`, Node.js `>=24.9.0`, ESM).
The official PowerShell executor (`dsh-pwsh-sandbox`), `pwsh` tool, and base
bundle entries remain untouched.

## Entrypoints

- `package.json`: package metadata, `files` whitelist, DSH compatibility map.
- `cordis.patch.yml`: Cordis bundle patch registering the plugin.
- `lib/index.js`: plugin entrypoint and status route registration.
- `lib/detect.js`: Git for Windows `bash.exe` detection logic.
- `lib/executor.js`: Git Bash command execution adapter.
- `lib/host-modules.js`: DSH host module resolution helpers.
- `lib/client.js`: Web settings card client entry (`./client`).
- `lib/schema.js`: configuration schema definitions.
- `locale/`: localized UI strings.
- `scripts/check.rs`: local verification loop (rustc, syntax, tests, E2E, secrets;
  `#![forbid(unsafe_code)]`, std only, `rustc --edition 2021`).
- `test/`: `node:test` unit suites, Linux/Windows Rust E2E scripts, sandbox probe.
- `test/e2e.rs`, `test/e2e-windows.rs`: pure-Rust Linux and Windows Web host E2E
  suites (same std-only, edition 2021 constraints).
- `docs/`: install, security, verification, ADR, and DSH upgrade guides.

## Verification Commands

```bash
# Compile and run the Rust verification scripts (warnings denied)
rustc --edition 2021 -D warnings scripts/check.rs -o /tmp/check-rs
/tmp/check-rs --fast            # rustc + syntax + node:test + secret scan
/tmp/check-rs                   # full loop incl. Linux Web E2E
npm test                        # node --test test/*.test.mjs
npm run scan:secrets            # betterleaks git --no-banner --redact .

# Compile standalone E2E binaries
rustc --edition 2021 -D warnings test/e2e.rs -o /tmp/e2e-rs
rustc --edition 2021 -D warnings test/e2e-windows.rs -o /tmp/e2e-windows-rs
```

## CI Workflows

- `.github/workflows/linux-tests.yml`: Linux unit + Web E2E matrix on PRs.
- `.github/workflows/windows-smoke.yml`: Windows live tests, Edge settings
  card, and ACL sandbox probe on PRs.
- `.github/workflows/dist-integrity.yml`: `npm pack` tarball check against
  `SHA256SUMS` and `dshReleases` parity.
- `.github/workflows/gitleaks.yml`: SHA-256 verified `betterleaks` and
  `gitleaks` scans.

## Conventions

- Keep changes strictly additive; never alter official PowerShell behavior or
  weaken ACL sandbox fail-closed policy.
- Whenever any file listed in `package.json` `files` changes, regenerate
  `SHA256SUMS` so `dist-integrity.yml` passes.
- For DSH version upgrades, follow [docs/updating-dsh.md](docs/updating-dsh.md).
  `package.json` (`dsh.compatibility.dshReleases`) is the single source of
  truth and workflow matrices are derived automatically via
  `scripts/dsh-matrix.mjs` (do not manually edit them).
- Pin GitHub Actions by full commit SHA with `persist-credentials: false`,
  `permissions: contents: read`, and explicit `timeout-minutes`.
