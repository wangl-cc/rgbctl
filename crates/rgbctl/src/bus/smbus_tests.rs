// SPDX-License-Identifier: GPL-2.0-or-later

use super::{
    BusLock, SmbusError, discover_dimm_buses_in, is_supported_dimm_smbus_adapter, lock_error,
};
use crate::error::RetryDisposition;
use nix::errno::Errno;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "rgbctl-smbus-{}-{}-{name}",
        std::process::id(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ))
}

fn create_sysfs_adapter(
    pci_root: &Path,
    bus_root: &Path,
    pci_slot: &str,
    bus_name: &str,
    adapter_name: &str,
    vendor: &str,
    device: &str,
) {
    let pci_dir = pci_root.join(pci_slot);
    let adapter_dir = pci_dir.join(bus_name);
    fs::create_dir_all(&adapter_dir).unwrap();
    fs::write(pci_dir.join("vendor"), format!("{vendor}\n")).unwrap();
    fs::write(pci_dir.join("device"), format!("{device}\n")).unwrap();
    fs::write(adapter_dir.join("name"), format!("{adapter_name}\n")).unwrap();
    symlink(&adapter_dir, bus_root.join(bus_name)).unwrap();
}

#[test]
fn recognizes_amd_piix4_port0_and_intel_i801_only() {
    assert!(is_supported_dimm_smbus_adapter(
        "smbus piix4 adapter port 0 at 0b00",
        "0x1022",
        "0x790b",
    ));
    assert!(is_supported_dimm_smbus_adapter(
        "smbus i801 adapter at f040",
        "0x8086",
        "0x7a23",
    ));
    // Auxiliary port 2 and GPU I2C buses must be excluded.
    assert!(!is_supported_dimm_smbus_adapter(
        "smbus piix4 adapter port 2 at 0b00",
        "0x1022",
        "0x790b",
    ));
    assert!(!is_supported_dimm_smbus_adapter(
        "nvidia i2c adapter 0 at 1:00.0",
        "0x10de",
        "0x2684",
    ));
}

#[test]
fn discovers_matching_adapters_sorted_by_bus_number() {
    let root = temp_path("discover");
    let pci_root = root.join("devices");
    let bus_root = root.join("bus");
    let dev_root = root.join("dev");
    fs::create_dir_all(&bus_root).unwrap();
    fs::create_dir_all(&dev_root).unwrap();

    create_sysfs_adapter(
        &pci_root,
        &bus_root,
        "0000:00:14.0",
        "i2c-10",
        "SMBus PIIX4 adapter port 0 at 0b00",
        "0x1022",
        "0x790B",
    );
    create_sysfs_adapter(
        &pci_root,
        &bus_root,
        "0000:00:14.1",
        "i2c-2",
        "SMBus I801 adapter at efa0",
        "0x8086",
        "0x7a23",
    );
    create_sysfs_adapter(
        &pci_root,
        &bus_root,
        "0000:01:00.0",
        "i2c-3",
        "NVIDIA i2c adapter",
        "0x10de",
        "0x1234",
    );
    fs::write(dev_root.join("i2c-2"), []).unwrap();
    fs::write(dev_root.join("i2c-10"), []).unwrap();

    let buses = discover_dimm_buses_in(&bus_root, &dev_root).unwrap();
    assert_eq!(buses.len(), 2);
    assert_eq!(buses[0].path(), dev_root.join("i2c-2"));
    assert_eq!(buses[1].path(), dev_root.join("i2c-10"));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reports_missing_adapter_as_retryable() {
    let root = temp_path("none");
    let pci_root = root.join("devices");
    let bus_root = root.join("bus");
    let dev_root = root.join("dev");
    fs::create_dir_all(&bus_root).unwrap();
    fs::create_dir_all(&dev_root).unwrap();

    create_sysfs_adapter(
        &pci_root,
        &bus_root,
        "0000:00:14.0",
        "i2c-0",
        "unrelated adapter",
        "0x1022",
        "0x790b",
    );

    let error = discover_dimm_buses_in(&bus_root, &dev_root).err().unwrap();
    assert!(matches!(error, SmbusError::NoAdapterFound));
    assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bus_lock_rejects_a_second_holder() {
    let path = temp_path("lock");
    fs::write(&path, []).unwrap();

    let first = BusLock::acquire(&path).unwrap();
    let Err(error) = BusLock::acquire(&path) else {
        panic!("a second holder unexpectedly acquired the lock");
    };
    assert!(matches!(error, SmbusError::LockBusy { .. }));
    assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);
    drop(first);
    assert!(BusLock::acquire(&path).is_ok());
    fs::remove_file(path).unwrap();
}

#[test]
fn only_explicit_pre_access_conditions_are_retryable() {
    assert_eq!(
        SmbusError::NoAdapterFound.retry_disposition(),
        RetryDisposition::AfterDelay
    );
    assert_eq!(
        SmbusError::LockOpen {
            path: PathBuf::from("/dev/i2c-1"),
            source: io::Error::from(io::ErrorKind::NotFound),
        }
        .retry_disposition(),
        RetryDisposition::AfterDelay
    );
    assert_eq!(
        lock_error(Path::new("/dev/i2c-1"), Errno::EAGAIN).retry_disposition(),
        RetryDisposition::AfterDelay
    );
    assert_eq!(
        lock_error(Path::new("/dev/i2c-1"), Errno::EINVAL).retry_disposition(),
        RetryDisposition::Never
    );
}
