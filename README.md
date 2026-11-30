# rgbctl

`rgbctl` is a lightweight, CLI-first, one-shot RGB controller for explicitly allowlisted Linux hardware. Its protocol implementations and compatibility checks are adapted from [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB), constrained by strict host and device allowlists rather than general bus scanning.

## Prerequisites

- Linux with root access (or permissions on the target `/dev/i2c-*` device)
- Rust 1.85 or newer to build from source
- Kernel modules required by the matched transport loaded before running manually (for the currently allowlisted AMD SMBus profile: `i2c-dev` and `i2c-piix4`, e.g. `sudo modprobe i2c-dev i2c-piix4`)

## Build and install

Build and install the CLI binary from a source checkout:

```bash
cargo build --release --locked
sudo install -Dm755 target/release/rgbctl /usr/local/bin/rgbctl
```

For optional boot-time execution via `systemd` (including NixOS), see [systemd integration](docs/systemd.md).

## Usage

Verify the host allowlist and hardware signature without changing lighting state:

```bash
sudo rgbctl probe dram
```

Apply a one-shot lighting mode:

```bash
sudo rgbctl set dram off
sudo rgbctl set dram rainbow
```

Apply using the `DEVICE:MODE` syntax (primarily used by the `systemd` template unit):

```bash
sudo rgbctl apply dram:off
sudo rgbctl apply dram:rainbow
```

`rgbctl` exits immediately after the operation; it does not run as a daemon, monitor devices, or persist lighting state to controller NVM.

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success (including `--help` and `--version`) |
| `2` | Invalid CLI arguments, unknown device/mode name, or malformed `DEVICE:MODE` |
| `75` | Temporary pre-access failure (`EX_TEMPFAIL`); safe to retry after a delay (SMBus adapter not yet present, `/dev/i2c-*` not yet created, or `flock` busy) |
| `1` | Non-retryable runtime error (unmatched hardware profile, driver open failure, verification/firmware mismatch, unsupported mode for the matched driver, or mid-write failure) |

## Safety model

`rgbctl` refuses to touch hardware unless the host DMI identity, transport adapter, fixed device addresses, and controller-specific compatibility checks all match an allowlisted profile. It never scans I2C buses, accesses SPD EEPROMs (`0x50..=0x57`), remaps ENE addresses (`0x77`), or writes persistent save registers.

Hardware protocols are reverse-engineered (via OpenRGB) and not vendor-documented. These checks reduce wrong-target risk but cannot guarantee firmware safety or prove hardware health. See [Supported hardware and adding devices](docs/hardware.md) for details.

## Documentation

- [Supported hardware and adding devices](docs/hardware.md) — validated hardware table, safety caveats, and how to inspect a host or add a new OpenRGB-backed profile
- [systemd integration](docs/systemd.md) — installing `rgbctl@.service`, enabling/switching boot modes, and troubleshooting
- [Architecture](docs/architecture.md) — workspace boundaries, module layers, safety invariants, and guide for adding new drivers

## Development

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
```

## License and acknowledgements

Licensed under [GPL-2.0-or-later](LICENSE).

The ENE SMBus controller implementation is derived from OpenRGB's [ENESMBusController](https://gitlab.com/CalcProgrammer1/OpenRGB/-/tree/7b1817a0b8f4c775872da178d431266484a4d582/Controllers/ENESMBusController).
