<!-- markdownlint-disable MD013 -->

# Fedora IoT installation

Build the local RPM from a source checkout with Rust 1.85 or newer:

```bash
cargo install cargo-generate-rpm --version 0.21.0 --locked
cargo build --release --locked
cargo generate-rpm -p crates/rgbctl-cli
```

Install the generated RPM as a new rpm-ostree deployment and reboot:

```bash
sudo rpm-ostree install ./target/generate-rpm/rgbctl-*.x86_64.rpm
rpm-ostree status
sudo systemctl reboot
```

After reboot, probe the supported device before enabling the boot-time action:

```bash
sudo rgbctl probe dram
sudo systemctl enable --now rgbctl@dram:off.service
```

The service is a oneshot action; a successful instance showing `inactive (dead)` is normal.

To use rainbow at boot instead, disable the off instance before enabling rainbow:

```bash
sudo systemctl disable --now rgbctl@dram:off.service
sudo systemctl enable --now rgbctl@dram:rainbow.service
```

To uninstall, disable the instance first and remove the package:

```bash
sudo systemctl disable --now rgbctl@dram:off.service
sudo rpm-ostree uninstall rgbctl
sudo systemctl reboot
```

To roll back the complete deployment:

```bash
sudo rpm-ostree rollback
sudo systemctl reboot
```

Deployment rollback does not undo I2C writes that have already been performed.
