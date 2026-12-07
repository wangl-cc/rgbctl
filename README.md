# rgbctl

`rgbctl` is a lightweight, CLI-first, one-shot RGB controller for Linux. Its bus discovery, device model, and protocol checks are derived from [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB), constrained to known RGB buses and conservative hardware verification.

## Usage

```bash
sudo rgbctl list              # List discovered devices and supported modes
sudo rgbctl probe dram        # Match verified devices without changing lighting
sudo rgbctl probe dram/1      # Match a single physical DIMM slot
sudo rgbctl set dram off      # Turn off all DRAM lighting
sudo rgbctl set dram/1 rainbow
sudo rgbctl apply dram:off    # Apply TARGET:MODE (used by systemd)
```

`rgbctl` exits immediately after the operation and does not persist state to controller NVM. Run `rgbctl --help` for exit codes.

## Safety & Disclaimer

> **Warning**: `rgbctl` communicates directly with hardware over shared buses (`SMBus`/I2C) using reverse-engineered, undocumented protocols adapted from OpenRGB. **Use at your own risk.**

- **Even `list` and `probe` are not guaranteed risk-free**: while `rgbctl` skips SPD EEPROMs (`0x50..=0x57`), avoids `0x77` address remapping, and performs a 16-byte read-only signature check first, confirming ENE firmware compatibility still requires an indirect register-select write (`0x00`) to read `0x1030`.
- **No cross-program bus lock**: cooperative `flock` locking only serializes multiple `rgbctl` invocations. **Do not run `rgbctl` concurrently with OpenRGB, vendor RGB software, or SMBus probing tools** (`sensors-detect`, etc.), as interleaved multi-step SMBus transfers can corrupt device state.
- **Volatile writes only**: lighting changes target volatile registers and reset on power loss; disable boot services before replacing memory or changing hardware.

## Documentation

- [systemd integration](docs/systemd.md) — `rgbctl@.service` usage, NixOS module options, and logs
- [Development & Architecture](docs/development.md) — building from source, design, safety boundaries, supported hardware, and adding new devices

## License and acknowledgements

Licensed under [GPL-2.0-or-later](LICENSE).

The ENE SMBus controller and detector are derived from OpenRGB's [ENESMBusController](https://gitlab.com/CalcProgrammer1/OpenRGB/-/tree/7b1817a0b8f4c775872da178d431266484a4d582/Controllers/ENESMBusController).
