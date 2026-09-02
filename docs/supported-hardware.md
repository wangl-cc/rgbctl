<!-- markdownlint-disable MD013 -->

# Supported hardware

Only the exact profile below is supported. The I2C bus number is discovered dynamically at runtime.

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

Matching this profile reduces the risk of writing to the wrong target. It is not a health check or a guarantee of hardware or firmware safety.
