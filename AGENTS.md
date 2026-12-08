# AGENTS.md

Engineering principles and invariants for contributing to `rgbctl`.

## Workspace boundaries

- **Core library (`crates/rgbctl`)**: owns shared buses, device/driver abstractions, hardware discovery, and driver-agnostic errors. Keep it free of CLI flags, `systemd` syntax, stdout formatting, and process exit codes.
- **CLI binary (`crates/rgbctl-cli`)**: owns argument parsing, `systemd` template instance parsing, error-chain reporting, exit-code mapping (`RetryDisposition::AfterDelay` -> `75`, runtime errors -> `1`, CLI errors -> `2`), and RPM/DEB packaging metadata.

## Device & driver design

- **Follow OpenRGB's domain split**: classify hardware by `DeviceType` and implement `Device` per independently addressable physical unit (each with its own associated `Mode` type). Never introduce a single global `Mode` enum shared across unrelated hardware.
- **Stable device IDs**: derive `Device::id_suffix()` from a hardware-anchored property (slot/address/PCI/USB location), never from discovery array indices that shift when hardware is added or removed.
- **Share transport layers**: place bus discovery, locking, and I/O traits in `bus/` so multiple drivers share one transport implementation.
- **Group mode consistency**: when targeting multiple devices in `DeviceRegistry::apply`, validate mode parsing across all matched targets before issuing writes so unsupported modes fail cleanly up front.

## Module & test layout

- Use `foo/mod.rs` for directory modules and place substantial unit tests in a sibling `*_tests.rs` file (`#[cfg(test)] #[path = "foo_tests.rs"] mod tests;`) instead of creating extra test subdirectories.
- Every driver must have unit tests using a mocked transport verifying detector compatibility/exclusion logic and write-failure isolation.

## Hardware safety principles

1. **Scoped discovery & read-first identification**: only probe explicitly supported bus controllers and safe address/endpoint ranges, and never touch non-lighting areas (e.g. SPD/EEPROMs). Complete read-only signature or OS hardware-ID matching before sending any protocol-required indirect register-select write, and never perform address remapping or SPD page-switching writes during discovery.
2. **Volatile defaults**: use volatile lighting registers by default and avoid persistent NVM/Flash writes unless explicitly requested and verified safe for that device.
3. **Reject incompatible firmware & never retry hardware I/O**: enforce known-incompatible firmware/hardware exclusions, and never mark hardware detection, verification, or write errors retryable (only pre-access OS conditions such as missing device nodes or busy `flock` may return `RetryDisposition::AfterDelay`).
4. **Honest concurrency & risk boundaries**: userspace `flock` only serializes `rgbctl` instances against each other—it cannot block OpenRGB, `sensors-detect`, or kernel drivers on shared buses. Never claim device discovery is guaranteed risk-free on reverse-engineered protocols.

## Rust, packaging, & documentation

- **Respect MSRV**: stay compatible with `rust-version` in root `Cargo.toml` (avoid language features stabilized in newer toolchains).
- **Platform-agnostic systemd**: keep `systemd/rgbctl@.service` free of vendor-specific PCI/chipset driver hardcoding.
- **Single source of truth for docs**: keep `README.md` minimal (usage + safety disclaimer + doc links), `docs/systemd.md` focused on systemd/NixOS integration, and `docs/development.md` as the home for architecture, supported hardware, build instructions, and driver onboarding.

## Required checks

```bash
cargo +nightly fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
```
