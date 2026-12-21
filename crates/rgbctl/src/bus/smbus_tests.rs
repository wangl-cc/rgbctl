use std::{
    fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use i2cdev::linux::LinuxI2CError;
use nix::errno::Errno;

use super::{
    BusLock, LinuxSmbusTarget, SmbusError, SmbusIo, discover_dimm_buses_in, expected_pci_vendor,
    has_errno, lock_error,
};
use crate::error::RetryDisposition;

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
    assert_eq!(
        expected_pci_vendor("smbus piix4 adapter port 0 at 0b00"),
        Some("0x1022"),
    );
    assert_eq!(
        expected_pci_vendor("smbus i801 adapter at f040"),
        Some("0x8086"),
    );
    // Auxiliary port 2 and GPU I2C buses must be excluded.
    assert_eq!(
        expected_pci_vendor("smbus piix4 adapter port 2 at 0b00"),
        None,
    );
    assert_eq!(expected_pci_vendor("nvidia i2c adapter 0 at 1:00.0"), None);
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

#[test]
fn matches_errno_in_either_i2c_error_representation() {
    for (code, expected) in [(Errno::EBUSY, true), (Errno::EACCES, false)] {
        let code = code as i32;
        assert_eq!(
            has_errno(&LinuxI2CError::Errno(code), Errno::EBUSY),
            expected
        );
        assert_eq!(
            has_errno(
                &LinuxI2CError::Io(io::Error::from_raw_os_error(code)),
                Errno::EBUSY
            ),
            expected
        );
    }
    assert!(!has_errno(
        &LinuxI2CError::Io(io::Error::from(io::ErrorKind::PermissionDenied)),
        Errno::EBUSY
    ));
}

#[test]
fn only_a_missing_ack_counts_as_no_response() {
    assert!(LinuxSmbusTarget::is_no_response(&LinuxI2CError::Errno(
        Errno::ENXIO as i32
    )));
    for code in [Errno::EIO, Errno::EAGAIN, Errno::EBUSY, Errno::ETIMEDOUT] {
        assert!(
            !LinuxSmbusTarget::is_no_response(&LinuxI2CError::Errno(code as i32)),
            "{code}"
        );
    }
}

#[test]
fn rejects_matching_adapter_name_with_wrong_pci_vendor() {
    let root = temp_path("wrong-vendor");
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
        "SMBus PIIX4 adapter port 0 at 0b00",
        "0x8086",
        "0x790b",
    );
    create_sysfs_adapter(
        &pci_root,
        &bus_root,
        "0000:00:1f.4",
        "i2c-1",
        "SMBus I801 adapter at efa0",
        "0x1022",
        "0x7a23",
    );

    let error = discover_dimm_buses_in(&bus_root, &dev_root).err().unwrap();
    assert!(matches!(error, SmbusError::NoAdapterFound));

    fs::remove_dir_all(root).unwrap();
}
