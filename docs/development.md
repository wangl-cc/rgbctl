# Development & Architecture

`rgbctl` is a two-crate Cargo workspace modeled after OpenRGB's separation between shared buses, protocol detectors, per-device controllers (`RGBController`), and CLI/process presentation.

## Workspace layout

```text
crates/
├── rgbctl/                  # Core hardware library (no CLI or systemd syntax)
│   └── src/
│       ├── lib.rs           # Public API exports
│       ├── error.rs         # Driver-agnostic Error, ErrorKind, RetryDisposition
│       ├── device.rs        # DeviceType, ModeInfo, Device trait (associated Mode), DynDevice
│       ├── registry.rs      # DeviceRegistry, DeviceSelector, coordinated preflight/apply
│       ├── registry_tests.rs
│       ├── bus/
│       │   ├── mod.rs
│       │   ├── smbus.rs     # Shared SMBus discovery, Rc<BusLock>, and SmbusIo
│       │   └── smbus_tests.rs
│       └── drivers/
│           ├── mod.rs
│           ├── ene.rs       # Per-DIMM EneDramDevice<T> (EneMode) & detector
│           └── ene_tests.rs
└── rgbctl-cli/              # Binary crate (`rgbctl`)
    ├── src/
    │   ├── main.rs          # list / probe / set / apply, error chains, exit codes
    │   └── cli.rs           # clap commands & systemd TARGET:MODE parser
    └── tests/cli.rs         # End-to-end CLI argument & exit-code tests
```

## Core abstractions

1. **Shared Bus Layer (`bus::smbus`)**: Like OpenRGB's `i2c_smbus_interface`, `bus::smbus` owns sysfs adapter discovery, cooperative `flock` locking (`Rc<BusLock>` shared across all DIMMs on the same physical bus), and the `SmbusIo` trait.
2. **Per-Device `Device` Trait & Associated `Mode` (`device`)**:
   - `DeviceType` (`dram`, `motherboard`, `gpu`, `led-strip`) classifies hardware categories rather than pretending a category is a unique ID.
   - Each physical controller implements `Device` with its own `type Mode: FromStr`, `supported_modes()`, and a stable hardware-derived `id_suffix()` (for ENE DRAM: `address - 0x70`, yielding `dram/1` and `dram/3` so adding or removing other DIMMs never shifts IDs).
   - `DynDevice` has a blanket `impl<D: Device> DynDevice for D`, letting `DeviceRegistry` store heterogeneous devices without wrapper boilerplate.
3. **Protocol Detectors & Drivers (`drivers`)**: Each driver module provides a detector that verifies hardware compatibility on a shared bus before constructing any `Device` instance, so unverified hardware is never exposed.
4. **Registry Orchestration (`registry`)**: `DeviceRegistry::discover()` collects verified devices, builds `<device_type>/<id_suffix>` IDs, parses `DeviceSelector` targets (`dram`, `dram/1`, `all`), and validates `validate_mode()` across **all** selected devices before issuing any writes.

## Supported buses and hardware

### SMBus controllers (`bus::smbus`)

Only known DIMM/chipset SMBus host controllers are opened (GPU DDC, Thunderbolt, and unrelated I2C buses are excluded):

| Platform | Sysfs adapter name prefix | PCI Vendor ID | PCI Device ID |
| --- | --- | --- | --- |
| AMD FCH / PIIX4 | `smbus piix4 adapter port 0` | `0x1022` | `0x790b`, `0x780b` |
| Intel ICH / PCH (i801) | `smbus i801 adapter` | `0x8086` | any |

### Drivers

| Driver | Device type | Candidate targets | Modes | Verified hardware |
| --- | --- | --- | --- | --- |
| `drivers::ene` | `dram` | `0x70..=0x76` | `off`, `rainbow` | 2x ADATA/XPG D500G 32 GB DDR5 (`AX5U6000C3032G-DW500G`) on MSI MPG B850 EDGE TI WIFI |

#### ENE SMBus safety invariants

- SPD EEPROMs (`0x50..=0x57`), ENE address remapping (`0x77`), and persistent save registers (`0x80F8`, `0x80F9`) are never touched.
- Empty slots returning `ENXIO`/`EREMOTEIO` (no ACK) are skipped quietly.
- Every populated target must match the 16-byte ENE signature (`0xA0..=0xAF`) and must not carry the NUL-terminated `"Micron\0"` incompatible firmware marker at `0x1030`.
- No `unsafe` code (enforced workspace-wide via `[workspace.lints.rust] unsafe_code = "forbid"`).

## Adding a new OpenRGB-derived device

1. **Inspect your buses** (for SMBus devices, ensure `i2c-dev` plus `i2c-piix4` or `i2c-i801` are loaded):
   ```bash
   for dev in /sys/bus/i2c/devices/i2c-*; do
     name=$(cat "$dev/name" 2>/dev/null)
     real=$(readlink -f "$dev")
     echo "$(basename "$dev"): name='$name' path='$real'"
   done
   ```
2. **Add bus support (if needed)** in `crates/rgbctl/src/bus/` (for example extending `is_supported_dimm_smbus_adapter` or adding a USB HID bus module).
3. **Implement `Device` and a detector** in `crates/rgbctl/src/drivers/<protocol>.rs`, defining the device's own `Mode` type and OpenRGB-derived preflight checks.
4. **Register the detector** in `DeviceRegistry::discover()` in `crates/rgbctl/src/registry.rs`.
5. **Verify** with `sudo rgbctl list` and `sudo rgbctl probe <target>` before applying any mode.

## Build and install

Requires Linux with root (or `/dev/i2c-*` access), Rust 1.85+, and the SMBus kernel modules for your platform loaded (e.g. `sudo modprobe i2c-dev i2c-piix4` on AMD, or `i2c-i801` on Intel):

```bash
cargo build --release --locked
sudo install -Dm755 target/release/rgbctl /usr/local/bin/rgbctl
```

## Checks

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
```
