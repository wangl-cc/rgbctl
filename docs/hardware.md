# Supported hardware and adding devices

`rgbctl` discovers devices dynamically across known-safe buses using OpenRGB-derived protocol detectors rather than binding to a single machine's DMI table.

## Supported buses and drivers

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

#### ENE SMBus safety checks

For every candidate address in `0x70..=0x76`, `drivers::ene` enforces:

1. SPD EEPROMs (`0x50..=0x57`) and ENE address remapping (`0x77`) are never touched.
2. Empty slots returning `ENXIO`/`EREMOTEIO` (no ACK) are skipped quietly.
3. Every populated target must match the 16-byte ENE signature (`0xA0..=0xAF`).
4. Every target must not carry the NUL-terminated `"Micron\0"` incompatible ENE firmware marker at register `0x1030` (read via command `0x00` / `0x81` without writing lighting command-value register `0x01`).

## Adding a new OpenRGB-derived device or driver

Hardware protocols and quirk checks are intended to come from [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) and be validated on real hardware:

1. **Inspect your buses** (for SMBus devices, ensure `i2c-dev` plus `i2c-piix4` or `i2c-i801` are loaded):
   ```bash
   for dev in /sys/bus/i2c/devices/i2c-*; do
     name=$(cat "$dev/name" 2>/dev/null)
     real=$(readlink -f "$dev")
     echo "$(basename "$dev"): name='$name' path='$real'"
   done
   ```
2. **Add bus support (if needed)** in `crates/rgbctl/src/bus/` (for example extending `is_supported_dimm_smbus_adapter` or adding a USB HID bus module).
3. **Implement `Device` and a detector** under `crates/rgbctl/src/drivers/<protocol>/`, defining the device's own `Mode` type (which may carry parameters such as colors or speed) and safety preflight checks derived from OpenRGB's `Controllers/`.
4. **Register the detector** in `DeviceRegistry::discover()` in `crates/rgbctl/src/registry.rs`.
5. **Verify** with `cargo test --locked --workspace --all-features`, `sudo rgbctl list`, and `sudo rgbctl probe <target>` before applying any mode.
