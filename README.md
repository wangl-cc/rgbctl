# rgbctl

`rgbctl` is a lightweight, CLI-first, one-shot RGB controller for Linux. Its bus discovery, device model, and protocol safety checks are derived from [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB), constrained to safe buses and strict device verification rather than blind I2C scanning.

## Prerequisites

- Linux with root access (or permissions on the target `/dev/i2c-*` device)
- Rust 1.85 or newer to build from source
- Kernel modules for your SMBus controller loaded before running manually (e.g. `sudo modprobe i2c-dev i2c-piix4` on AMD, or `i2c-i801` on Intel)

## Build and install

Build and install the CLI binary from a source checkout:

```bash
cargo build --release --locked
sudo install -Dm755 target/release/rgbctl /usr/local/bin/rgbctl
```

For optional boot-time execution via `systemd` (including NixOS), see [systemd integration](docs/systemd.md).

## Usage

List discovered RGB devices, their instance IDs, and the lighting modes each device supports:

```bash
sudo rgbctl list
```

Verify matching devices without changing lighting state:

```bash
sudo rgbctl probe dram
sudo rgbctl probe dram/0
```

Apply a lighting mode to all devices of a type or to a single instance:

```bash
sudo rgbctl set dram off
sudo rgbctl set dram/0 rainbow
sudo rgbctl set all off
```

Apply using the `TARGET:MODE` syntax (primarily used by the `systemd` template unit):

```bash
sudo rgbctl apply dram:off
sudo rgbctl apply dram/0:rainbow
```

`rgbctl` exits immediately after the operation; it does not run as a daemon, monitor devices, or persist lighting state to controller NVM.

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success (including `--help` and `--version`) |
| `2` | Invalid CLI arguments, unknown target selector, or malformed `TARGET:MODE` |
| `75` | Temporary pre-access failure (`EX_TEMPFAIL`); safe to retry after a delay (SMBus adapter not yet present, `/dev/i2c-*` not yet created, or `flock` busy) |
| `1` | Non-retryable runtime error (no matching devices, bus/permission error, verification/firmware mismatch, unsupported mode for the target device, or mid-write failure) |

## Safety model

`rgbctl` only opens known DIMM/chipset SMBus host controllers (never GPU DDC or arbitrary I2C buses) and only probes safe candidate addresses. It never scans SPD EEPROMs (`0x50..=0x57`), remaps ENE addresses (`0x77`), or writes persistent save registers.

Hardware protocols are reverse-engineered (via OpenRGB) and not vendor-documented. These checks reduce wrong-target risk but cannot guarantee firmware safety or prove hardware health. See [Supported hardware and adding devices](docs/hardware.md) for details.

## Documentation

- [Supported hardware and adding devices](docs/hardware.md) — supported buses/drivers, safety checks, and how to add new OpenRGB-derived detectors
- [systemd integration](docs/systemd.md) — installing `rgbctl@.service`, NixOS module options, enabling/switching boot modes, and troubleshooting
- [Architecture](docs/architecture.md) — OpenRGB-aligned `bus` / `device` / `drivers` / `registry` layers and safety invariants

## Development

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
```

## License and acknowledgements

Licensed under [GPL-2.0-or-later](LICENSE).

The ENE SMBus controller and detector are derived from OpenRGB's [ENESMBusController](https://gitlab.com/CalcProgrammer1/OpenRGB/-/tree/7b1817a0b8f4c775872da178d431266484a4d582/Controllers/ENESMBusController).
