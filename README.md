# rgbctl

`rgbctl` is a lightweight, CLI-first, one-shot RGB controller for Linux. Its bus discovery, device model, and protocol safety checks are derived from [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB), constrained to safe buses and strict verification rather than blind I2C scanning.

## Usage

```bash
sudo rgbctl list              # List discovered devices and supported modes
sudo rgbctl probe dram        # Verify matching devices without changing lighting
sudo rgbctl probe dram/1      # Verify a single physical DIMM slot
sudo rgbctl set dram off      # Turn off all DRAM lighting
sudo rgbctl set dram/1 rainbow
sudo rgbctl apply dram:off    # Apply TARGET:MODE (used by systemd)
```

`rgbctl` exits immediately after the operation and does not persist state to controller NVM. Run `rgbctl --help` for exit codes.

## Documentation

- [systemd integration](docs/systemd.md) — installing `rgbctl@.service`, NixOS module options, exit code retries, and troubleshooting
- [Development & Architecture](docs/development.md) — building from source, design, safety invariants, supported buses/drivers, and adding new devices

## License and acknowledgements

Licensed under [GPL-2.0-or-later](LICENSE).

The ENE SMBus controller and detector are derived from OpenRGB's [ENESMBusController](https://gitlab.com/CalcProgrammer1/OpenRGB/-/tree/7b1817a0b8f4c775872da178d431266484a4d582/Controllers/ENESMBusController).
