<!-- markdownlint-disable MD013 -->

# rgbctl

`rgbctl` is a low-dependency, CLI-first, one-shot RGB controller for explicitly supported Linux hardware. It is intended for local use and is not a general-purpose OpenRGB replacement.

## Build and install

Build and install the local CLI from a source checkout with Rust 1.85 or newer:

```bash
cargo build --release --locked
sudo install -Dm755 target/release/rgbctl /usr/local/bin/rgbctl
```

This installs the CLI only; it does not install a systemd unit.

## Usage

Probe the supported device without changing its state:

```bash
sudo rgbctl probe dram
```

Apply a one-shot state:

```bash
sudo rgbctl set dram off
sudo rgbctl set dram rainbow
```

The command exits after the operation and does not monitor or persist the setting.

Exit codes:

- `2`: invalid arguments or command format;
- `75`: a temporary error that may be retried later;
- `1`: another runtime error.

Exit code `75` follows the `EX_TEMPFAIL` convention and does not indicate a hardware fault.

## Supported hardware

Only the exact hardware profile listed in [Supported hardware](docs/supported-hardware.md) is supported. The I2C bus number is discovered dynamically.

## systemd

The Fedora RPM and Nix package both install the `rgbctl@.service` template.
On NixOS, import [the rgbctl module](https://github.com/wangl-cc/nixpkgs-loong#set-dram-lighting-at-boot) and set `services.rgbctl.dram.bootState` to `"off"` or `"rainbow"`.

For [Fedora IoT](docs/fedora-iot.md), install the RPM and enable the desired `DEVICE:STATE` instance:

```bash
sudo systemctl enable --now rgbctl@dram:off.service
```

To use rainbow at boot instead, disable the off instance before enabling rainbow:

```bash
sudo systemctl disable --now rgbctl@dram:off.service
sudo systemctl enable --now rgbctl@dram:rainbow.service
```

A successful oneshot service showing `inactive (dead)` is normal. systemd performs limited retries only for exit code `75`; argument errors, target mismatches, and state-write errors are not retried automatically.

## Safety

The program uses an exact allowlist for the DMI identity, SMBus adapter, and ENE addresses `0x71` and `0x73`. It checks the generic ENE signature and rejects the known-incompatible `Micron` ENE firmware marker before writing lighting state.

It does not scan the I2C bus, access SPD, use ENE address remapping, or save lighting state persistently. The firmware check uses the ENE register-selection command for readback but does not write the command-value register used to change lighting state. `flock` is a cooperative lock between rgbctl instances and does not prevent other I2C software from accessing the bus.

The ENE protocol is not vendor-documented. These restrictions reduce wrong-target risk but cannot guarantee hardware or firmware safety or prove device health.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
```

The workspace contains two packages:

- `rgbctl`: the library package, using `thiserror` for structured errors and exposing the hardware API;
- `rgbctl-cli`: the binary package, using `clap` for command-line parsing.

## Local RPM

Build a local RPM with `cargo-generate-rpm` 0.21.0:

```bash
cargo install cargo-generate-rpm --version 0.21.0 --locked
cargo build --release --locked
cargo generate-rpm -p crates/rgbctl-cli
```

The RPM is written to `target/generate-rpm/` and can be installed locally to provide the systemd unit. It is not published; there is no release or distribution workflow.

## License and acknowledgements

This project is licensed under [GPL-2.0-or-later](LICENSE).

The ENE controller implementation is based on the [OpenRGB ENE SMBus controller implementation](https://gitlab.com/CalcProgrammer1/OpenRGB/-/tree/7b1817a0b8f4c775872da178d431266484a4d582/Controllers/ENESMBusController).
