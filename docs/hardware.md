# Supported hardware and adding devices

`rgbctl` only operates on hardware configurations explicitly allowlisted in `crates/rgbctl/src/catalog.rs`. The I2C bus number is discovered dynamically at runtime from sysfs rather than hardcoded.

## Validated hardware

| Field | `msi-mpg-b850-edge-ti-wifi-dram-ene` |
| --- | --- |
| Logical device | `dram` |
| Driver | ENE SMBus (`drivers::ene`) |
| Supported modes | `off`, `rainbow` |
| Validated memory | 2x ADATA/XPG D500G 32 GB DDR5 (`AX5U6000C3032G-DW500G`) |
| DMI `board_vendor` | `Micro-Star International Co., Ltd.` |
| DMI `board_name` | `MPG B850 EDGE TI WIFI (MS-7E62)` |
| DMI `board_version` | `1.0` |
| DMI `product_name` | `MS-7E62` |
| SMBus adapter label | `AMD FCH DIMM SMBus port` |
| SMBus adapter name | `smbus piix4 adapter port 0 at 0b00` |
| SMBus PCI ID | `1022:790b` |
| Fixed ENE addresses | `0x71`, `0x73` |

### Runtime checks vs. validated configuration

At runtime, `rgbctl` verifies:

1. Exact host DMI fields (`board_vendor`, `board_name`, `board_version`, `product_name`).
2. Unique SMBus adapter match by normalized sysfs `name` and ancestor PCI `vendor`/`device` IDs.
3. Fixed ENE target addresses (`0x71`, `0x73`) without scanning the bus.
4. Generic 16-byte ENE signature (`0xA0..=0xAF`) on every target.
5. Absence of the known-incompatible NUL-terminated `"Micron\0"` ENE firmware marker at register `0x1030` (this readback selects an internal ENE register via command `0x00` and never writes the command-value register `0x01`).

The DIMM model and part number above record the hardware actually verified; `rgbctl` does not read SPD to authenticate the DIMM model. **Disable any boot-time `rgbctl@` systemd service before replacing DIMMs or motherboards**, and re-verify with `rgbctl probe` before re-enabling it.

## Adding a new allowlisted host or device

Hardware protocol details and safety checks are intended to come from [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) and be validated on real hardware before being added to the catalog.

### 1. Collect host DMI fields

```bash
for f in board_vendor board_name board_version product_name; do
  printf '%s: %s\n' "$f" "$(cat /sys/class/dmi/id/$f)"
done
```

### 2. Inspect I2C/SMBus adapters (for SMBus devices)

Make sure the relevant kernel modules are loaded (for example `i2c-dev` plus `i2c-piix4` on AMD or `i2c-i801` on Intel), then inspect sysfs:

```bash
for dev in /sys/bus/i2c/devices/i2c-*; do
  name=$(cat "$dev/name" 2>/dev/null)
  real=$(readlink -f "$dev")
  echo "$(basename "$dev"): name='$name' path='$real'"
done
```

Locate the ancestor PCI directory containing `vendor` and `device` files to confirm the exact `pci_vendor_id` and `pci_device_id`.

### 3. Verify protocol and addresses against OpenRGB

Before adding a profile:

- Confirm the controller protocol, signature check, firmware quirk checks, and register/report sequence in OpenRGB's `Controllers/` source tree.
- Confirm the fixed device addresses on your machine using OpenRGB or non-destructive reads; never include SPD EEPROM addresses (`0x50..=0x57`) or ENE remapping (`0x77`).
- Add the new `HardwareProfile` entry in `crates/rgbctl/src/catalog.rs` (and a new driver module under `crates/rgbctl/src/drivers/` if it uses a protocol other than ENE SMBus; see [Architecture](architecture.md)).
- Validate with `cargo test --locked --workspace --all-features` and `sudo rgbctl probe <device>` before applying any mode.
