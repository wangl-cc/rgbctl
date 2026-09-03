<!-- markdownlint-disable MD013 -->

# Supported hardware

The configuration below is the only configuration validated on real hardware. The I2C bus number is discovered dynamically at runtime.

| Component | Supported value |
| --- | --- |
| Device | `dram` |
| Memory | 2x ADATA/XPG D500G 32 GB DDR5 DIMMs |
| Part number | `AX5U6000C3032G-DW500G` |
| DMI board vendor | `Micro-Star International Co., Ltd.` |
| DMI board name | `MPG B850 EDGE TI WIFI (MS-7E62)` |
| DMI board version | `1.0` |
| DMI product name | `MS-7E62` |
| SMBus adapter label | `AMD FCH DIMM SMBus port` |
| SMBus adapter name | `smbus piix4 adapter port 0 at 0b00` |
| SMBus adapter PCI ID | `1022:790b` |
| ENE RGB addresses | `0x71`, `0x73` |

At runtime, rgbctl verifies the DMI fields, SMBus adapter name and PCI ID, fixed ENE addresses, generic ENE signature, and absence of the known-incompatible `Micron` firmware marker. The memory model and part number above record the validated configuration; rgbctl does not authenticate the DIMM model.

These checks reduce the risk of writing to the wrong target. They are not a health check or a guarantee that unvalidated hardware or firmware is compatible. Disable the boot service before replacing DIMMs, and do not re-enable it until the new configuration has been independently verified.
