// SPDX-License-Identifier: GPL-2.0-or-later

//! Shared Linux SMBus discovery, cooperative `flock` locking, and I/O primitives.
//!
//! Modeled after OpenRGB's `i2c_smbus_interface`: bus enumeration and locking
//! live here so multiple SMBus protocol drivers share one transport layer.
//!
//! Safety boundary: only known DIMM/chipset SMBus host controllers are opened
//! (never GPU DDC, Thunderbolt, or arbitrary I2C buses).

use crate::error::RetryDisposition;
use i2cdev::core::I2CDevice;
use i2cdev::linux::{LinuxI2CDevice, LinuxI2CError};
use nix::errno::Errno;
use nix::fcntl::{FlockArg, flock};
use std::error::Error as StdError;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use thiserror::Error;

pub(crate) const SYSFS_I2C_DEVICES: &str = "/sys/bus/i2c/devices";
pub(crate) const DEV_ROOT: &str = "/dev";

/// Errors raised during SMBus adapter discovery, locking, or opening.
#[derive(Debug, Error)]
pub enum SmbusError {
    #[error("cannot read I2C adapter directory {}", path.display())]
    AdapterDirectory {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot read an entry in I2C adapter directory {}", path.display())]
    AdapterEntry {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot inspect I2C adapter {}", path.display())]
    AdapterInspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "no supported DIMM SMBus adapter found (ensure i2c-dev and SMBus driver modules are loaded)"
    )]
    NoAdapterFound,
    #[error("cannot open {} for locking", path.display())]
    LockOpen {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot exclusively lock {}; another controller may be running", path.display())]
    LockBusy {
        path: PathBuf,
        #[source]
        source: Errno,
    },
    #[error("cannot exclusively lock {}", path.display())]
    LockFailed {
        path: PathBuf,
        #[source]
        source: Errno,
    },
    #[error("cannot open {} at address 0x{address:02X}", path.display())]
    TargetOpen {
        path: PathBuf,
        address: u16,
        #[source]
        source: LinuxI2CError,
    },
}

impl SmbusError {
    /// Returns whether this bus error is temporary and safe to retry after a delay.
    pub fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::NoAdapterFound | Self::LockBusy { .. } => RetryDisposition::AfterDelay,
            Self::LockOpen { source, .. } if source.kind() == io::ErrorKind::NotFound => {
                RetryDisposition::AfterDelay
            }
            _ => RetryDisposition::Never,
        }
    }
}

fn lock_error(path: &Path, source: Errno) -> SmbusError {
    if source == Errno::EAGAIN {
        SmbusError::LockBusy {
            path: path.to_owned(),
            source,
        }
    } else {
        SmbusError::LockFailed {
            path: path.to_owned(),
            source,
        }
    }
}

/// Cooperative non-blocking exclusive lock on a `/dev/i2c-*` device node.
///
/// Shared via `Rc<BusLock>` among all device instances residing on the same
/// physical SMBus within a single `rgbctl` process.
pub struct BusLock {
    _file: File,
}

impl BusLock {
    pub(crate) fn acquire(path: &Path) -> Result<Self, SmbusError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|source| SmbusError::LockOpen {
                path: path.to_owned(),
                source,
            })?;
        flock(file.as_raw_fd(), FlockArg::LockExclusiveNonblock)
            .map_err(|source| lock_error(path, source))?;
        Ok(Self { _file: file })
    }
}

/// Shared SMBus I/O trait implemented by Linux I2C targets and test mocks.
pub trait SmbusIo {
    /// Transport-specific error type.
    type Error: StdError + Send + Sync + 'static;

    /// Returns `true` when an error simply indicates no device ACKed at this address.
    fn is_no_ack(error: &Self::Error) -> bool;

    /// SMBus `read_byte_data(register)`.
    fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error>;
    /// SMBus `write_word_data(register, value)`.
    fn write_word_data(&mut self, register: u8, value: u16) -> Result<(), Self::Error>;
    /// SMBus `write_byte_data(register, value)`.
    fn write_byte_data(&mut self, register: u8, value: u8) -> Result<(), Self::Error>;
}

/// Linux `/dev/i2c-*` target bound to a single 7-bit address and sharing the bus lock.
pub struct LinuxSmbusTarget {
    device: LinuxI2CDevice,
    _bus_lock: Rc<BusLock>,
}

impl SmbusIo for LinuxSmbusTarget {
    type Error = LinuxI2CError;

    fn is_no_ack(error: &Self::Error) -> bool {
        match error {
            LinuxI2CError::Errno(errno) => {
                matches!(*errno, code if code == Errno::ENXIO as i32 || code == Errno::EREMOTEIO as i32)
            }
            LinuxI2CError::Io(io_err) => matches!(
                io_err.raw_os_error(),
                Some(code) if code == Errno::ENXIO as i32 || code == Errno::EREMOTEIO as i32
            ),
        }
    }

    fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error> {
        self.device.smbus_read_byte_data(register)
    }

    fn write_word_data(&mut self, register: u8, value: u16) -> Result<(), Self::Error> {
        self.device.smbus_write_word_data(register, value)
    }

    fn write_byte_data(&mut self, register: u8, value: u8) -> Result<(), Self::Error> {
        self.device.smbus_write_byte_data(register, value)
    }
}

/// Discovered and exclusively locked SMBus host adapter.
pub struct SmbusBus {
    path: PathBuf,
    adapter_name: String,
    lock: Rc<BusLock>,
}

impl SmbusBus {
    /// Discovers all supported DIMM/chipset SMBus adapters and locks each one.
    pub(crate) fn discover_dimm_buses() -> Result<Vec<Self>, SmbusError> {
        discover_dimm_buses_in(Path::new(SYSFS_I2C_DEVICES), Path::new(DEV_ROOT))
    }

    /// Returns the `/dev/i2c-*` device node path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the normalized sysfs adapter name.
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Opens a single 7-bit target address on this locked SMBus.
    pub fn open_target(&self, address: u16) -> Result<LinuxSmbusTarget, SmbusError> {
        let device =
            LinuxI2CDevice::new(&self.path, address).map_err(|source| SmbusError::TargetOpen {
                path: self.path.clone(),
                address,
                source,
            })?;
        Ok(LinuxSmbusTarget {
            device,
            _bus_lock: Rc::clone(&self.lock),
        })
    }
}

fn is_supported_dimm_smbus_adapter(name: &str, pci_vendor: &str, pci_device: &str) -> bool {
    match pci_vendor {
        // AMD FCH / PIIX4 primary DIMM SMBus port (port 0 at 0b00; port 2 at 0b00 is auxiliary).
        "0x1022" => {
            matches!(pci_device, "0x790b" | "0x780b")
                && name.starts_with("smbus piix4 adapter port 0")
        }
        // Intel ICH/PCH SMBus controller (i2c-i801).
        "0x8086" => name.starts_with("smbus i801 adapter"),
        _ => false,
    }
}

pub(crate) fn discover_dimm_buses_in(
    sysfs_root: &Path,
    dev_root: &Path,
) -> Result<Vec<SmbusBus>, SmbusError> {
    let mut matches: Vec<(u32, PathBuf, String)> = Vec::new();

    let entries = fs::read_dir(sysfs_root).map_err(|source| SmbusError::AdapterDirectory {
        path: sysfs_root.to_owned(),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| SmbusError::AdapterEntry {
            path: sysfs_root.to_owned(),
            source,
        })?;
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        let Some(bus_str) = file_name.strip_prefix("i2c-") else {
            continue;
        };
        let Ok(bus_num) = bus_str.parse::<u32>() else {
            continue;
        };

        let adapter_path = entry.path();
        let Ok(name) = normalized_sysfs_value(&adapter_path.join("name")) else {
            continue;
        };
        let Some((vendor, device)) =
            pci_identity(&adapter_path).map_err(|source| SmbusError::AdapterInspect {
                path: adapter_path.clone(),
                source,
            })?
        else {
            continue;
        };

        if is_supported_dimm_smbus_adapter(&name, &vendor, &device) {
            matches.push((bus_num, dev_root.join(file_name), name));
        }
    }

    if matches.is_empty() {
        return Err(SmbusError::NoAdapterFound);
    }

    matches.sort_by_key(|(bus_num, _, _)| *bus_num);
    let mut buses = Vec::with_capacity(matches.len());
    for (_, path, adapter_name) in matches {
        let lock = Rc::new(BusLock::acquire(&path)?);
        buses.push(SmbusBus {
            path,
            adapter_name,
            lock,
        });
    }
    Ok(buses)
}

fn normalized_sysfs_value(path: &Path) -> io::Result<String> {
    Ok(fs::read_to_string(path)?.trim().to_ascii_lowercase())
}

fn pci_identity(adapter_path: &Path) -> io::Result<Option<(String, String)>> {
    for ancestor in fs::canonicalize(adapter_path)?.ancestors() {
        let vendor_path = ancestor.join("vendor");
        let device_path = ancestor.join("device");
        if vendor_path.is_file() && device_path.is_file() {
            return Ok(Some((
                normalized_sysfs_value(&vendor_path)?,
                normalized_sysfs_value(&device_path)?,
            )));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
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
}
