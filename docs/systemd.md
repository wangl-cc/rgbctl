# systemd integration

`systemd/rgbctl@.service` is a `Type=exec` template unit for applying a lighting mode at boot. It is included in the RPM/DEB packages at `/usr/bin/rgbctl` (if installing from source to `/usr/local/bin/rgbctl`, override `ExecStart=` via `systemctl edit rgbctl@.service`).

## NixOS

The Nix package installs `rgbctl@.service` automatically. On NixOS, import [the rgbctl module](https://github.com/wangl-cc/nixpkgs-loong#set-dram-lighting-at-boot) and set `services.rgbctl.dram.bootState` to `"off"` or `"rainbow"`.

## Usage

The service passes its `TARGET:MODE` instance name to `rgbctl apply`. Supported targets include `dram`, `dram-1`, and `all`.

```bash
sudo systemctl enable --now rgbctl@dram:off.service
```

Because `rgbctl` exits immediately and `Restart=no`, `systemctl status` showing `inactive (dead)` after a successful run is normal. `RestartForceExitStatus=75` retries only temporary pre-access errors (e.g. SMBus/udev not yet ready or busy `flock`).

If a matching device cannot be verified because an SMBus transfer failed, the service fails without changing any lighting and is not retried. Run `sudo rgbctl list` to see the affected device and the cause. This check is best effort: on Intel SMBus controllers, a DIMM that times out on its first read looks like an empty slot and is left unchanged without an error.

To switch boot modes, disable the current instance before enabling the new one:

```bash
sudo systemctl disable --now rgbctl@dram:off.service
sudo systemctl enable --now rgbctl@dram:rainbow.service
```

Inspect logs with `journalctl -u 'rgbctl@dram:off.service' -b`.
