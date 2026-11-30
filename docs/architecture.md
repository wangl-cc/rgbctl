# Architecture

`rgbctl` is organized as a two-crate Cargo workspace with a clear split between hardware control logic and CLI/process concerns.

## Workspace layout

```text
crates/
├── rgbctl/                  # Core hardware library (no CLI or systemd syntax)
│   └── src/
│       ├── lib.rs           # Public API exports
│       ├── model.rs         # Logical DeviceId and Mode types
│       ├── error.rs         # Driver-agnostic Error, ErrorKind, RetryDisposition
│       ├── catalog.rs       # Allowlisted HardwareProfile registry and matching
│       ├── controller.rs    # DeviceController orchestration (catalog -> driver)
│       ├── platform/
│       │   ├── mod.rs
│       │   ├── dmi.rs       # Shared Linux DMI host identity reader & matcher
│       │   └── i2c.rs       # Linux sysfs I2C adapter discovery & flock BusLock
│       └── drivers/
│           ├── mod.rs       # Uniform Driver trait & DriverSpec dispatch
│           └── ene/
│               ├── mod.rs   # ENE SMBus protocol driver (OpenRGB-derived)
│               └── tests.rs # Isolated mock SMBus & protocol unit tests
└── rgbctl-cli/              # Binary crate (`rgbctl`)
    ├── src/
    │   ├── main.rs          # Command dispatch, error-chain printing, exit codes
    │   └── cli.rs           # clap commands & systemd DEVICE:MODE parser
    └── tests/
        └── cli.rs           # End-to-end binary argument & exit-code tests
```

## Crate responsibilities

- **`rgbctl` (library)**:
  - Owns logical identifiers (`DeviceId`, `Mode`), host/transport discovery (`platform`), protocol drivers (`drivers`), the allowlist catalog (`catalog`), and the `DeviceController` facade (`controller`).
  - Exposes a driver-agnostic `Error` carrying `ErrorKind`, `RetryDisposition`, and the full underlying `source()` chain.
  - Knows nothing about CLI flags, `DEVICE:MODE` systemd instance syntax, stdout formatting, or numeric exit codes.
- **`rgbctl-cli` (binary)**:
  - Parses `probe`, `set`, and `apply` commands with `clap`, including `DEVICE:MODE` parsing for `systemd` template instances.
  - Maps `RetryDisposition::AfterDelay` to exit code `75` (`EX_TEMPFAIL`), other runtime failures to `1`, and CLI parsing errors to `2`.

## Execution flow

1. `DeviceController::open(device_id)` reads host DMI fields once via `platform::dmi::HostDmi::read`.
2. `catalog::select_profile` finds the **unique** allowlisted `HardwareProfile` matching both host DMI and `device_id` (rejecting zero or ambiguous matches).
3. `DriverSpec::open` discovers the required OS transport (for SMBus: sysfs adapter matching + non-blocking `flock`), then opens the concrete driver (`Box<dyn Driver>`). Transport resources such as `BusLock` are owned by the driver that needs them, not by `DeviceController`.
4. `DeviceController::verify` delegates to `Driver::verify`.
5. `DeviceController::apply(mode)` checks `Driver::supported_modes()` first (returning `ErrorKind::UnsupportedMode` before touching hardware), then delegates to `Driver::apply(mode)`, which runs full preflight verification across all targets before issuing any state write.

## Safety invariants

Every driver and catalog entry should uphold these invariants:

- **No blind bus scanning**: only explicitly allowlisted addresses/devices are opened.
- **Preflight before write**: all targets for a logical device must pass verification before any lighting-state write is issued to any target.
- **No persistent NVM writes**: changes remain volatile and reversible on power cycle.
- **Conservative retry policy**: only explicitly temporary pre-access failures (missing adapter, missing device node, busy `flock`) return `RetryDisposition::AfterDelay`. Verification and write failures always return `RetryDisposition::Never`.
- **No `unsafe` code**: enforced workspace-wide via `[workspace.lints.rust] unsafe_code = "forbid"`.

## Adding a new OpenRGB-derived driver

1. **Transport (if needed)**: add a module under `crates/rgbctl/src/platform/` (for example `hid.rs` for USB HID devices) with unit tests covering discovery and error retry classification.
2. **Driver**: create `crates/rgbctl/src/drivers/<protocol>/mod.rs` (plus `tests.rs` with a transport mock) implementing the `Driver` trait. Document the OpenRGB controller reference commit and protocol safety invariants in the module header.
3. **Dispatch**: add a variant to `DriverSpec` in `crates/rgbctl/src/drivers/mod.rs`.
4. **Model (if needed)**: add new `DeviceId` or `Mode` variants in `crates/rgbctl/src/model.rs` (unsupported modes are rejected automatically per driver via `Driver::supported_modes()`).
5. **Catalog & docs**: register the validated `HardwareProfile` in `crates/rgbctl/src/catalog.rs` and document the validated configuration in [Supported hardware](hardware.md).
