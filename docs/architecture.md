# Architecture

`rgbctl` is organized as a two-crate Cargo workspace modeled after OpenRGB's separation between shared buses, protocol detectors, per-device controllers (`RGBController`), and CLI/process presentation.

## Workspace layout

```text
crates/
├── rgbctl/                     # Core hardware library (no CLI or systemd syntax)
│   └── src/
│       ├── lib.rs              # Public API exports
│       ├── error.rs            # Driver-agnostic Error, ErrorKind, RetryDisposition
│       ├── device.rs           # Device trait (associated Mode), DynDevice erasure,
│       │                       # DeviceType, ModeInfo, and DeviceSelector
│       ├── bus/
│       │   ├── mod.rs
│       │   └── smbus.rs        # Shared SMBus discovery, Rc<BusLock>, and SmbusIo
│       ├── drivers/
│       │   ├── mod.rs
│       │   └── ene/
│       │       ├── mod.rs      # Per-DIMM EneDramDevice<T> (EneMode) & detector
│       │       └── tests.rs    # Isolated mock SMBus & detector unit tests
│       └── registry.rs         # DeviceRegistry: discovery, ID assignment, batch apply
└── rgbctl-cli/                 # Binary crate (`rgbctl`)
    ├── src/
    │   ├── main.rs             # list / probe / set / apply, error chains, exit codes
    │   └── cli.rs              # clap commands & systemd TARGET:MODE parser
    └── tests/cli.rs            # End-to-end CLI argument & exit-code tests
```

## Core abstractions

### 1. Shared Bus Layer (`bus`)
Like OpenRGB's `i2c_smbus_interface`, `bus::smbus` owns sysfs adapter discovery, cooperative `flock` locking (`Rc<BusLock>` shared across all DIMMs on the same physical bus), and the `SmbusIo` trait. Future SMBus protocol drivers reuse this layer directly without duplicating bus discovery or lock management.

### 2. Per-Device `Device` Trait & Associated `Mode` (`device`)
- `DeviceType` (`dram`, `motherboard`, `gpu`, `led-strip`) classifies hardware categories rather than pretending a category is a unique ID.
- Each physical controller (such as one DIMM slot at `0x71`) implements `Device` with its own `type Mode: FromStr` and `supported_modes()`. Modes are owned by the device, not by a global enum.
- `RegisteredDevice<D>` implements the object-safe `DynDevice` trait automatically for any `D: Device`, allowing `DeviceRegistry` to hold heterogeneous devices in a single list and parse mode strings through each target device's own `Mode` type.
- `DeviceSelector` selects either a whole category (`dram`), a single instance (`dram/0`), or `all`. Instance IDs use `/` so they never collide with `systemd`'s `TARGET:MODE` colon separator.

### 3. Protocol Detectors & Drivers (`drivers`)
Each protocol module provides:
- A detector function (e.g. `ene::detect_on_bus`) that safely probes candidate addresses/endpoints on a shared bus, skips empty slots, rejects incompatible firmware, and returns individual `DynDevice` instances.
- A `Device` implementation enforcing protocol safety checks.

### 4. Registry Orchestration (`registry`)
`DeviceRegistry::discover()` runs all detectors and assigns deterministic per-type IDs (`dram/0`, `dram/1`, ...). When applying a mode to multiple selected devices (e.g. `rgbctl set dram off`), `DeviceRegistry::apply` runs `verify()` across **all** selected devices first (preflight) before issuing any writes.

## Safety invariants

- **No blind bus scanning**: only known DIMM/chipset SMBus host controllers and safe candidate addresses are probed.
- **Preflight before write**: all selected devices must pass verification before any lighting-state write occurs.
- **No persistent NVM writes**: changes remain volatile and reversible on power cycle.
- **Conservative retry policy**: only temporary pre-access bus conditions (missing adapter, missing `/dev/i2c-*`, busy `flock`) return `RetryDisposition::AfterDelay` (exit `75`). Verification, mode-parse, and write errors always return `RetryDisposition::Never` (exit `1`).
- **No `unsafe` code**: enforced workspace-wide via `[workspace.lints.rust] unsafe_code = "forbid"`.
