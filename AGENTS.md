# AGENTS.md

Engineering principles and invariants for contributing to `rgbctl`.

## Workspace boundaries

- **Core library (`crates/rgbctl`)**: owns shared buses, device/driver abstractions, hardware discovery, and driver-agnostic errors. Keep it free of CLI flags, `systemd` syntax, stdout formatting, and process exit codes.
- **CLI binary (`crates/rgbctl-cli`)**: owns argument parsing, `systemd` template instance parsing, error-chain reporting, exit-code mapping, and packaging metadata.

## Device & driver design

- **Follow OpenRGB's domain split**: classify hardware by `DeviceType` and implement `Device` per independently addressable physical unit (each with its own associated `Mode` type). Never introduce a single global `Mode` enum shared across unrelated hardware.
- **Stable device IDs**: derive `Device::id_suffix()` from a hardware-anchored property (slot/address/PCI/USB location), never from discovery array indices that shift when hardware is added or removed.
- **Share transport layers**: place bus discovery, locking, and I/O traits in `bus/` so multiple drivers share one transport implementation.

## Module & test layout

- Use `foo/mod.rs` for directory modules and place substantial unit tests in a sibling `*_tests.rs` file (`#[cfg(test)] #[path = "foo_tests.rs"] mod tests;`) instead of creating extra test subdirectories.
- Every driver must have unit tests using a mocked transport that verify detector filtering/compatibility checks and write failure isolation.

## Hardware safety principles

1. **Scoped discovery & verify-on-detect**: only probe explicitly supported bus controllers and safe address/endpoint ranges, and verify hardware compatibility during detection before constructing a `Device` instance. Never blindly scan arbitrary buses.
2. **Non-destructive defaults**: avoid non-lighting regions (e.g. SPD/EEPROMs) and persistent NVM save writes unless explicitly required and verified.
3. **Preflight before write**: validate mode support across **all** targeted devices before issuing any state write.
4. **Conservative retries**: mark only temporary pre-access conditions (missing bus/device node, busy lock) as retryable; verification, mode, and write failures must never be retried automatically.

## Rust, packaging, & documentation

- **Respect MSRV**: stay compatible with `rust-version` in root `Cargo.toml` (avoid language features stabilized in newer toolchains).
- **Platform-agnostic systemd**: keep `systemd/rgbctl@.service` free of vendor-specific PCI/chipset driver hardcoding.
- **Single source of truth for docs**: keep `README.md` minimal (usage + entry points), `docs/systemd.md` focused on systemd/NixOS integration, and `docs/development.md` as the home for architecture, supported hardware, build instructions, and driver onboarding.

## Required checks

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
```
