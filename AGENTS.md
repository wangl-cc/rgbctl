# AGENTS.md

Guidelines and invariants for contributing to `rgbctl`.

## Project structure & boundaries

`rgbctl` is a two-crate Cargo workspace (`crates/rgbctl` + `crates/rgbctl-cli`) for OpenRGB-derived, one-shot RGB hardware control on Linux.

- **`crates/rgbctl` (library)**: owns shared buses (`bus/`), the `Device` / `DynDevice` abstractions (`device.rs`), protocol drivers & detectors (`drivers/`), `DeviceRegistry` / `DeviceSelector` (`registry.rs`), and driver-agnostic errors (`error.rs`). Never introduce CLI flags, `TARGET:MODE` parsing, stdout formatting, or numeric exit codes here.
- **`crates/rgbctl-cli` (binary)**: owns `clap` command parsing (`cli.rs`), `TARGET:MODE` parsing for `systemd`, error-chain reporting, exit code mapping (`0` / `1` / `2` / `75`), and RPM/DEB packaging metadata (`Cargo.toml`).

## Module & test layout

- Use `foo/mod.rs` for directory modules (`bus/mod.rs`, `drivers/mod.rs`).
- Place substantial unit tests in a sibling `*_tests.rs` file next to the module (`#[cfg(test)] #[path = "foo_tests.rs"] mod tests;`) rather than creating extra test subdirectories.
- Every driver must include unit tests with a mocked transport (e.g. `MockSmbus`) verifying preflight-before-write and failure isolation.

## Device & driver design rules

- **Model devices after OpenRGB**:
  - Use `DeviceType` (`dram`, `motherboard`, `gpu`, `led-strip`) for hardware categories; never create a hardcoded global `DeviceId` enum.
  - Implement `Device` per physical unit (e.g. one DIMM slot = one `EneDramDevice`) with its own associated `type Mode: FromStr`. Do **not** create a global `Mode` enum shared across unrelated hardware.
  - Implement `Device::id_suffix()` using a **stable hardware-derived identifier** (e.g. `address - 0x70` for ENE DRAM, yielding `dram/1` and `dram/3`, or PCI BDF for GPUs) so adding or removing devices never shifts existing IDs.
- **Reuse shared buses**: put transport discovery, `Rc<BusLock>`, and I/O traits in `crates/rgbctl/src/bus/` so multiple drivers share one transport layer.

## Hardware safety invariants (non-negotiable)

1. **No blind bus scanning**: only open known-safe controllers (e.g. DIMM/chipset SMBus host ports); never probe GPU DDC, Thunderbolt, or arbitrary I2C buses.
2. **Forbidden addresses & writes**: never access SPD EEPROMs (`0x50..=0x57`), ENE address remapping (`0x77`), or persistent controller NVM save registers (`0x80F8`, `0x80F9`).
3. **Preflight before write**: `DeviceRegistry::apply` must run `validate_mode()` and `verify()` across **all** matched devices before issuing any lighting write to any device.
4. **Conservative retry policy**: only temporary pre-access conditions (missing adapter, `/dev/i2c-*` not ready, busy `flock`) may return `RetryDisposition::AfterDelay` (exit `75`). Verification, mode parsing, and write errors must always return `RetryDisposition::Never` (exit `1`).
5. **No `unsafe` code**: enforced workspace-wide via `[workspace.lints.rust] unsafe_code = "forbid"`.

## Rust, CI, & systemd conventions

- **MSRV is Rust 1.85.0** (`edition = "2024"`). Do not use features stabilized after 1.85 (such as `let`-chains `if let ... && ...`).
- **`systemd/rgbctl@.service`**: keep it platform-agnostic (`Type=exec` for `RestartForceExitStatus=75`, `ExecStart=/usr/bin/rgbctl`, `modprobe@i2c-dev.service`, and `DevicePolicy=closed` with explicit `DeviceAllow=` entries). Do not hardcode vendor-specific PCI drivers like `i2c-piix4` or `i2c-i801` in the unit file.
- **CI vs Release**: `.github/workflows/ci.yml` runs checks, `systemd-analyze verify`, and RPM/DEB verification on PRs/pushes; `.github/workflows/release.yml` publishes `.rpm` and `.deb` packages to GitHub Releases on `v*` tags.

## Documentation rules

- `README.md`: keep minimal (one-line summary, `Usage`, `Documentation` links, `License`).
- `docs/systemd.md`: keep focused on unit usage, NixOS `services.rgbctl.dram.bootState`, and logs. Document exit codes in `rgbctl --help` (`after_help`) and `docs/systemd.md`, not in `README.md`.
- `docs/development.md`: single source of truth for architecture, supported buses/drivers, onboarding new OpenRGB-derived devices, build/install from source, and dev check commands.

## Required checks before committing

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
```
