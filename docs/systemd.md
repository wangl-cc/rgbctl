# systemd integration

`systemd/rgbctl@.service` is a hardened `Type=exec` template unit for applying a lighting mode automatically at boot (`Type=exec` is used rather than `Type=oneshot` because `systemd` rejects `RestartForceExitStatus=` on `oneshot` units).

## Install the binary and unit

Build and install both the CLI binary and the systemd template unit:

```bash
cargo build --release --locked
sudo install -Dm755 target/release/rgbctl /usr/local/bin/rgbctl
sudo install -Dm644 systemd/rgbctl@.service /etc/systemd/system/rgbctl@.service
sudo systemctl daemon-reload
```

Verify that hardware detection succeeds before enabling the service:

```bash
sudo rgbctl probe dram
```

> Note: `systemd/rgbctl@.service` expects `/usr/local/bin/rgbctl`. If you install the binary to a different path, update `ExecStart=` in the installed unit file (or override it via `systemctl edit`).

## NixOS

The Nix package installs the `rgbctl@.service` template automatically. On NixOS, import [the rgbctl module](https://github.com/wangl-cc/nixpkgs-loong#set-dram-lighting-at-boot) and set `services.rgbctl.dram.bootState` to `"off"` or `"rainbow"`.

## Enable and switch modes

The instance name uses the `TARGET:MODE` format, where `TARGET` can be a device type (`dram`), an instance ID (`dram/1`), or `all`:

```bash
sudo systemctl enable --now rgbctl@dram:off.service
```

Because `rgbctl` exits immediately after applying the mode and `Restart=no`, a successful run showing `inactive (dead)` in `systemctl status` is normal.

To switch the boot-time mode, disable the current instance before enabling the new one so both do not race on boot:

```bash
sudo systemctl disable --now rgbctl@dram:off.service
sudo systemctl enable --now rgbctl@dram:rainbow.service
```

## Retry and sandboxing behavior

- **Retries**: `Restart=no` with `RestartForceExitStatus=75` (`RestartSec=2s`, `StartLimitBurst=10` within `60s`). `systemd` retries only temporary pre-access failures (`EX_TEMPFAIL`, exit code `75`), such as the SMBus adapter or `/dev/i2c-*` node not being ready yet or another `rgbctl` process holding the bus lock.
- **Exit codes**:
  - `0`: success
  - `2`: invalid arguments, unknown target selector, or malformed `TARGET:MODE` (not retried)
  - `75`: temporary pre-access failure (`EX_TEMPFAIL`, retried by `systemd`)
  - `1`: non-retryable runtime error (no matching devices, verification failure, unsupported mode, or mid-write failure)
- **Kernel modules**: the unit requests `modprobe@i2c-dev.service` and `modprobe@i2c-piix4.service`. On Intel platforms (`i2c-i801`) or future non-I2C transports, adjust `Wants=`/`After=` and `DeviceAllow=` accordingly.
- **Device isolation**: `DevicePolicy=closed` with `DeviceAllow=char-i2c rw` restricts device-node access to I2C character devices.

## Uninstall

Disable any enabled instances before removing the unit and binary:

```bash
sudo systemctl disable --now rgbctl@dram:off.service
sudo rm -f /etc/systemd/system/rgbctl@.service /usr/local/bin/rgbctl
sudo systemctl daemon-reload
```

## Troubleshooting

Check service logs with:

```bash
journalctl -u 'rgbctl@dram:off.service' -b
```

- **Repeated exit `75`**: confirm the kernel modules are available (`lsmod | grep i2c`) and `/dev/i2c-*` exists, and check whether another `rgbctl` process is running. Note that `flock` is cooperative between `rgbctl` instances only and does not block external tools such as OpenRGB.
- **Exit `1` with `no matching RGB devices found`**: run `sudo rgbctl list` to see which devices were detected and check [Development & Architecture](development.md).
- **Exit `1` with `ENE signature mismatch` or `IncompatibleMicronFirmware`**: hardware does not match the expected ENE controller; do not force writes.
