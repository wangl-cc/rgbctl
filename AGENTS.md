# AGENTS.md

Engineering principles and invariants for contributing to `rgbctl`.

## Workspace boundaries & API design

- **Core library (`crates/rgbctl`)**: owns shared buses, device/driver abstractions, hardware discovery, and driver-agnostic errors. Keep it free of CLI flags, `systemd` syntax, stdout formatting, and process exit codes.
- **CLI binary (`crates/rgbctl-cli`)**: owns argument parsing, `systemd` template instance parsing, error-chain reporting, exit-code mapping (`RetryDisposition::AfterDelay` -> `75`, runtime errors -> `1`, CLI errors -> `2`), and RPM/DEB packaging metadata.
- **Express ownership in signatures.** Borrow read-only inputs such as `&str`, `&Path`, and `&[T]`. Transfer ownership when the receiver stores the value or needs an independent lifetime. Return owned snapshots where callers need them, as with `DeviceSummary`. Avoid allocations and clones that serve neither the ownership contract nor the operation.
- **Keep the API surface tied to its callers.** Use the narrowest visibility that serves the callers. Add traits and generic bounds when they express an actual variation, invariant, or testing boundary. Preserve behavior that existing callers rely on when changing the implementation.
- **Keep transports and drivers private.** The core library exposes discovery, device identities and summaries, mode application, and errors. Bus types, driver traits, and dependency types such as `LinuxI2CError` stay internal. Text forms such as `dram-1` belong to the CLI.

## Device & driver design

- **Follow OpenRGB's domain split**: classify hardware by `DeviceType` and implement `Device` per independently addressable physical unit (each with its own associated `Mode` type). Never introduce a single global `Mode` enum shared across unrelated hardware.
- **Stable device IDs**: derive `Device::id_suffix()` from a hardware-anchored property (slot/address/PCI/USB location), never from discovery array indices that shift when hardware is added or removed.
- **Put abstractions at their owning boundary.** `Device::Mode` keeps modes typed within a driver. `DeviceHandle` hides each driver's mode operations behind `DynDevice`. Keep bus discovery, locking, and I/O traits in `bus/`, where `SmbusIo` lets drivers use production and mock transports through the same interface.
- **Tie resource lifetime to ownership.** `BusLock` owns the file descriptor for the cooperative lock. Each opened SMBus target shares ownership of that lock so it stays held while any target is live, even after the discovery handle is dropped. Use `&mut` for operations that require exclusive access to the Rust device or transport handle.
- **Group application has two phases.** Pass the full list from `discover()` to `apply()`, including failed probes. Select by ID so preflight can reject unverified matches and validate mode parsing for the full batch before issuing lighting writes. During application, stop at the first failure and preserve the failed device ID, completed and total device counts, and source in `Error::Apply`. Completed writes are left in place, and the failed device may have received part of its register sequence.

## Module & test layout

- Use `foo/mod.rs` for directory modules and place substantial unit tests in a sibling `*_tests.rs` file (`#[cfg(test)] #[path = "foo_tests.rs"] mod tests;`) instead of creating extra test subdirectories.
- Keep ordinary workspace checks independent of physical RGB hardware. Use fake sysfs and device paths for bus discovery, mocked transport for each driver's compatibility checks and write-failure behavior, and fake devices for batch preflight and partial progress. Test process behavior such as argument errors and exit codes in `crates/rgbctl-cli/tests/cli.rs`.
- Put regressions at the narrowest boundary that reproduces the failure. Test private behavior from the owning module and use integration tests for public behavior and cross-module wiring. Isolate fixture state so tests can run in parallel.

## Error handling & hardware safety

Use `Result` for invalid input and operational failures. Preserve structured errors and their sources, and attach context at the layer that knows it, such as the bus path, device ID, or register. Reserve production `unwrap`, `expect`, and panics for locally established invariants. Distinguish a probe that cannot verify one candidate from a failure that aborts discovery. Detectors ignore empty addresses and foreign devices, and report incompatible firmware and failed transfers as `UnavailableDevice` so that an incomplete result is visible. A first read without a response counts as an empty address. This is best effort, because `i2c-i801` reports some timeouts the same way.

1. **Scoped discovery & read-first identification**: only probe explicitly supported bus controllers and safe address/endpoint ranges, and never touch non-lighting areas (e.g. SPD/EEPROMs). Complete read-only signature or OS hardware-ID matching before sending any protocol-required indirect register-select write, and never perform address remapping or SPD page-switching writes during discovery.
2. **Volatile defaults**: use volatile lighting registers by default and avoid persistent NVM/Flash writes unless explicitly requested and verified safe for that device.
3. **Reject incompatible firmware & never retry hardware I/O**. Enforce known-incompatible firmware and hardware exclusions. Only pre-access OS conditions such as missing device nodes or busy `flock` may return `RetryDisposition::AfterDelay`. At the target boundary, treat an address reserved by the kernel (`EBUSY` from `I2C_SLAVE`) as a skipped candidate via `SmbusAdapter::try_open_target`. Propagate other target-open errors.
4. **Honest concurrency & risk boundaries**: userspace `flock` only serializes `rgbctl` instances against each other—it cannot block OpenRGB, `sensors-detect`, or kernel drivers on shared buses. Never claim device discovery is guaranteed risk-free on reverse-engineered protocols.

## Build, packaging & documentation

- **Keep workspace code safe Rust.** Both crates inherit `unsafe_code = "forbid"`. Keep lint exceptions scoped and explain their reasoning at the suppression site. [Cargo.toml](Cargo.toml)
- **Keep dependency and feature changes scoped.** Prefer existing dependencies when they meet the requirement. Check dependency changes against the committed lockfile and MSRV. For Cargo feature changes, exercise the affected combinations, including default and no-default configurations where relevant.
- **Platform-agnostic systemd**: keep `systemd/rgbctl@.service` free of vendor-specific PCI/chipset driver hardcoding.
- **Single source of truth for docs**: keep `README.md` minimal (usage + safety disclaimer + doc links), `docs/systemd.md` focused on systemd/NixOS integration, and `docs/development.md` as the home for architecture, supported hardware, build instructions, and driver onboarding.
- **Document public API contracts in rustdoc.** Describe non-obvious side effects and ordering, failure and partial-progress behavior, and any intentional panic conditions. Keep these contracts with the API that provides them.

## Required checks

Use nightly for the unstable options in [rustfmt.toml](rustfmt.toml). Keep language and standard library usage within the `rust-version` declared in [Cargo.toml](Cargo.toml). For changes that can affect MSRV, also run the MSRV test command from [CI](.github/workflows/ci.yml).

For changes motivated by performance, measure the property being optimized on a representative workload. Keep the same correctness and hardware safety guarantees in the comparison.

```bash
cargo +nightly fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
```
