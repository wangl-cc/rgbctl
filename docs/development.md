# Development & Architecture

`rgbctl` is a two-crate Cargo workspace modeled after OpenRGB's separation between shared buses, protocol detectors, per-device controllers (`RGBController`), and CLI/process presentation.

## Workspace layout

```text
crates/
├── rgbctl/                  # Core hardware library (no CLI or systemd syntax)
│   └── src/
│       ├── lib.rs           # Public API exports
│       ├── error.rs         # Driver-agnostic Error and RetryDisposition
│       ├── device.rs        # Hardware identities, Device trait and DynDevice
│       ├── control.rs       # Device handles, discovery and batch application
│       ├── control_tests.rs
│       ├── bus/
│       │   ├── mod.rs
│       │   ├── smbus.rs     # Shared SMBus discovery, Arc<BusLock>, and SmbusIo
│       │   └── smbus_tests.rs
│       └── drivers/
│           ├── mod.rs
│           ├── ene.rs       # Per-DIMM EneDramDevice<T> (EneMode) & detector
│           └── ene_tests.rs
└── rgbctl-cli/              # Binary crate (`rgbctl`)
    ├── src/
    │   ├── main.rs          # Command dispatch, error chains, and exit codes
    │   ├── cli.rs           # clap commands & systemd TARGET:MODE parser
    │   └── target.rs        # Target syntax, names, and matching
    └── tests/cli.rs         # End-to-end CLI argument & exit-code tests
```

## Core abstractions

1. **Shared Bus Layer (`bus::smbus`)**: Like OpenRGB's `i2c_smbus_interface`, `bus::smbus` owns sysfs adapter discovery, cooperative `flock` locking (`Arc<BusLock>` shared across all DIMMs on the same physical bus), and the `SmbusIo` trait.
2. **Per-Device `Device` Trait & Associated `Mode` (`device`)**:
   - `DeviceType` classifies hardware categories. `DeviceId` combines the category with a hardware-derived suffix.
   - Each physical controller implements `Device` with its own `type Mode: FromStr`, `supported_modes()`, and a stable `id_suffix()`. ENE DRAM uses `address - 0x70`, so adding or removing other DIMMs on the same bus preserves the suffix.
   - Every `Device` implements `DynDevice` automatically. A `DeviceHandle` pairs these driver-specific mode operations with a read-only `DeviceSummary`. Dropping the last handle on a bus releases its lock.
3. **Protocol Detectors & Drivers (`drivers`)**: Each driver module provides a detector that verifies hardware compatibility on a shared bus before constructing any `Device` instance, so unverified hardware is never controlled. Empty addresses and foreign devices are ignored. Incompatible firmware and failed transfers are reported as `UnavailableDevice` with their cause. A first read that fails with `ENXIO` counts as an empty address. This is best effort, because `i2c-i801` also returns `ENXIO` for some communication timeouts.
4. **Discovery and batch control (`control`)**. `discover()` returns a `Vec<Result<DeviceHandle, UnavailableDevice>>` in probe order. The outer `Result` reports a `DiscoveryError` if discovery cannot complete. Inspect individual entries by reference and pass the full list to `apply()` with a predicate over `DeviceId`. Discarding failed entries would hide them from preflight.

If a matching device is unverified or rejects the mode, `apply()` fails before any lighting writes. An unverified device outside the selection does not block the operation. Known-incompatible devices are skipped when a verified device matches. Writes follow slice order and stop at the first failure, with progress reported in `Error::Apply`. Buses, drivers, and the `Device` traits stay internal.

The CLI defines target names such as `dram`, `dram-1`, and `all`. It turns a target into that predicate and reports when an explicit target matches no device.

## Supported buses and hardware

### SMBus controllers (`bus::smbus`)

Only known DIMM/chipset SMBus host controllers are opened (GPU DDC, Thunderbolt, and unrelated I2C buses are excluded):

| Platform | Sysfs adapter name prefix | PCI Vendor ID | Hardware verification status |
| --- | --- | --- | --- |
| AMD FCH / PIIX4 | `smbus piix4 adapter port 0` | `0x1022` | Verified on real hardware (`1022:790b`) |
| Intel ICH / PCH (i801) | `smbus i801 adapter` | `0x8086` | Adapted from OpenRGB / Linux `i2c-i801`; unit-tested with mock sysfs |

### Drivers

| Driver | Device type | Candidate targets | Modes | Verification status |
| --- | --- | --- | --- | --- |
| `drivers::ene` | `dram` | `0x70..=0x76` | `off`, `rainbow` | Verified on real hardware (DDR5 ENE RGB DIMMs on AMD AM5) |

## Safety & protocol boundaries

- **Scoped bus discovery**: only known DIMM/chipset SMBus host controllers are opened; SPD EEPROMs (`0x50..=0x57`), ENE `0x77` address remapping, DDR5 SPD page switching (`0x0B`), and persistent NVM save registers (`0x80F8`, `0x80F9`) are never used.
- **Read-first detection**: `drivers::ene` verifies all 16 read-only signature bytes (`0xA0..=0xAF`) before issuing the indirect register-select write (`write_word_data(0x00, 0x1030u16.swap_bytes())`) required by the ENE protocol to check and exclude `"Micron\0"` firmware.
- **Concurrency limits**: `BusLock` (`flock` on `/dev/i2c-*`) only serializes `rgbctl` instances with each other and cannot protect multi-step SMBus sequences against external tools (OpenRGB, vendor software, `sensors-detect`) or kernel drivers.
- **No automatic retry on hardware I/O**: only pre-access OS conditions (missing SMBus adapter, missing `/dev/i2c-*`, busy `flock`) return `RetryDisposition::AfterDelay` (`75`).

## Adding a new OpenRGB-derived device

1. **Inspect your buses** (for SMBus devices, ensure `i2c-dev` plus `i2c-piix4` or `i2c-i801` are loaded):
   ```bash
   for dev in /sys/bus/i2c/devices/i2c-*; do
     name=$(cat "$dev/name" 2>/dev/null)
     real=$(readlink -f "$dev")
     echo "$(basename "$dev"): name='$name' path='$real'"
   done
   ```
2. **Add bus support (if needed)** in `crates/rgbctl/src/bus/` (for example extending `expected_pci_vendor` or adding a USB HID bus module).
3. **Implement `Device` and a detector** in `crates/rgbctl/src/drivers/<protocol>.rs`, defining the device's own `Mode` type and OpenRGB-derived compatibility checks. Return an `UnavailableDevice` for a candidate that is incompatible or whose identification failed.
4. **Call the detector** from `discover()` in `crates/rgbctl/src/control.rs`. Share the locked bus with other detectors that need it and use `into_handles()` to preserve the result of every probe.
5. **Name new device types** in `crates/rgbctl-cli/src/target.rs` if you added a `DeviceType`. The compiler enforces `device_type_name()`, but not the `DEVICE_TYPES` list that makes the type selectable.
6. **Verify** the discovered devices and their supported modes with `sudo rgbctl list`. Pass a target to restrict the listing before applying a mode.

## Build and install

Requires Linux with root (or `/dev/i2c-*` access), Rust 1.85+, and the SMBus kernel modules for your platform loaded (e.g. `sudo modprobe i2c-dev i2c-piix4` on AMD, or `i2c-i801` on Intel):

```bash
cargo build --release --locked
sudo install -Dm755 target/release/rgbctl /usr/local/bin/rgbctl
```

The standalone `rgbctl-linux-x86_64` download and the RPM and DEB packages contain the same executable, statically linked against musl. It runs without glibc. Run `chmod +x rgbctl-linux-x86_64` after downloading the standalone executable. Both packages also include the systemd template.

Use these commands to test and build the GitHub release target locally.

```bash
rustup target add x86_64-unknown-linux-musl
cargo test --locked --workspace --all-features --target x86_64-unknown-linux-musl
cargo build --release --locked --target x86_64-unknown-linux-musl
target/x86_64-unknown-linux-musl/release/rgbctl --version
```

## Checks

Install the workspace formatter with `rustup toolchain install nightly --profile minimal --component rustfmt`.

```bash
cargo +nightly fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
```

After changing the systemd template, verify both instance forms on a system with `/usr/bin/rgbctl` installed.

```bash
systemd-analyze verify --man=no \
  systemd/rgbctl@.service:rgbctl@dram:off.service \
  systemd/rgbctl@.service:rgbctl@dram-1:off.service
```

After changing the packaging configuration or upgrading the packaging tools, build both packages with the commands in `.github/workflows/release.yml`. Check that each package includes the license, the unit at `/usr/lib/systemd/system/rgbctl@.service`, and an executable at `/usr/bin/rgbctl` identical to `dist/rgbctl-linux-x86_64`.
