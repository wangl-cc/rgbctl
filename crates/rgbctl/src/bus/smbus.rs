//! Shared Linux SMBus discovery, cooperative `flock` locking, and I/O primitives.
//!
//! Modeled after OpenRGB's `i2c_smbus_interface`: bus enumeration and locking
//! live here so multiple SMBus protocol drivers share one transport layer.
//!
//! Safety boundary: only known DIMM/chipset SMBus host controllers are opened
//! (never GPU DDC, Thunderbolt, or arbitrary I2C buses).

use std::{
    error::Error as StdError,
    fs::{self, File, OpenOptions},
    io,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::Arc,
};

use i2cdev::{
    core::I2CDevice,
    linux::{LinuxI2CDevice, LinuxI2CError},
};
use nix::{
    errno::Errno,
    fcntl::{FlockArg, flock},
};
use thiserror::Error;

use crate::error::RetryDisposition;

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
/// Shared via `Arc<BusLock>` among all device instances residing on the same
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

    /// SMBus `read_byte_data(register)`.
    fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error>;
    /// SMBus `write_word_data(register, value)`.
    fn write_word_data(&mut self, register: u8, value: u16) -> Result<(), Self::Error>;
    /// SMBus `write_byte_data(register, value)`.
    fn write_byte_data(&mut self, register: u8, value: u8) -> Result<(), Self::Error>;

    /// Returns whether `error` is how the transport reports an address without a
    /// device. The transport may report some other failures the same way.
    fn is_no_response(error: &Self::Error) -> bool;
}

/// Linux `/dev/i2c-*` target bound to a single 7-bit address and sharing the bus lock.
pub struct LinuxSmbusTarget {
    device: LinuxI2CDevice,
    _bus_lock: Arc<BusLock>,
}

impl SmbusIo for LinuxSmbusTarget {
    type Error = LinuxI2CError;

    fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error> {
        self.device.smbus_read_byte_data(register)
    }

    fn write_word_data(&mut self, register: u8, value: u16) -> Result<(), Self::Error> {
        self.device.smbus_write_word_data(register, value)
    }

    fn write_byte_data(&mut self, register: u8, value: u8) -> Result<(), Self::Error> {
        self.device.smbus_write_byte_data(register, value)
    }

    fn is_no_response(error: &Self::Error) -> bool {
        // `i2c-piix4` and `i2c-i801` both report a missing ACK as `ENXIO`, and use
        // other codes for collisions and a busy controller. `i2c-i801` also reports
        // a device communication timeout as `ENXIO`, so this cannot prove absence.
        has_errno(error, Errno::ENXIO)
    }
}

/// Discovered and exclusively locked SMBus host adapter.
pub struct SmbusAdapter {
    path: PathBuf,
    lock: Arc<BusLock>,
}

impl SmbusAdapter {
    /// Discovers all supported DIMM/chipset SMBus adapters and locks each one.
    pub(crate) fn discover_dimm_buses() -> Result<Vec<Self>, SmbusError> {
        discover_dimm_buses_in(Path::new(SYSFS_I2C_DEVICES), Path::new(DEV_ROOT))
    }

    /// Returns the `/dev/i2c-*` device node path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens a single 7-bit target address on this locked SMBus.
    fn open_target(&self, address: u16) -> Result<LinuxSmbusTarget, SmbusError> {
        let device =
            LinuxI2CDevice::new(&self.path, address).map_err(|source| SmbusError::TargetOpen {
                path: self.path.clone(),
                address,
                source,
            })?;
        Ok(LinuxSmbusTarget {
            device,
            _bus_lock: Arc::clone(&self.lock),
        })
    }

    /// Opens a single 7-bit target address, returning `Ok(None)` when a kernel
    /// driver already owns that address (`EBUSY`).
    ///
    /// Unlike userspace concurrency (handled by [`BusLock`]), `I2C_SLAVE` returning
    /// `EBUSY` means a Linux kernel `i2c_client` driver is bound to that address,
    /// so candidate probing skips it rather than retrying or using `I2C_SLAVE_FORCE`.
    pub fn try_open_target(&self, address: u16) -> Result<Option<LinuxSmbusTarget>, SmbusError> {
        match self.open_target(address) {
            Ok(target) => Ok(Some(target)),
            Err(SmbusError::TargetOpen { source, .. }) if has_errno(&source, Errno::EBUSY) => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

fn has_errno(error: &LinuxI2CError, expected: Errno) -> bool {
    let code = match error {
        LinuxI2CError::Errno(code) => Some(*code),
        LinuxI2CError::Io(source) => source.raw_os_error(),
    };
    code == Some(expected as i32)
}

fn expected_pci_vendor(name: &str) -> Option<&'static str> {
    if name.starts_with("smbus piix4 adapter port 0") {
        // AMD FCH / PIIX4 primary DIMM SMBus port (excludes auxiliary port 2).
        Some("0x1022")
    } else if name.starts_with("smbus i801 adapter") {
        // Intel ICH/PCH SMBus controller (i2c-i801).
        Some("0x8086")
    } else {
        None
    }
}

pub(crate) fn discover_dimm_buses_in(
    sysfs_root: &Path,
    dev_root: &Path,
) -> Result<Vec<SmbusAdapter>, SmbusError> {
    let mut matches: Vec<(u32, PathBuf)> = Vec::new();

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
        let Some(expected_vendor) = expected_pci_vendor(&name) else {
            continue;
        };
        let Some(vendor) =
            pci_vendor(&adapter_path).map_err(|source| SmbusError::AdapterInspect {
                path: adapter_path.clone(),
                source,
            })?
        else {
            continue;
        };

        if vendor == expected_vendor {
            matches.push((bus_num, dev_root.join(file_name)));
        }
    }

    if matches.is_empty() {
        return Err(SmbusError::NoAdapterFound);
    }

    matches.sort_by_key(|(bus_num, _)| *bus_num);
    let mut buses = Vec::with_capacity(matches.len());
    for (_, path) in matches {
        let lock = Arc::new(BusLock::acquire(&path)?);
        buses.push(SmbusAdapter { path, lock });
    }
    Ok(buses)
}

fn normalized_sysfs_value(path: &Path) -> io::Result<String> {
    Ok(fs::read_to_string(path)?.trim().to_ascii_lowercase())
}

fn pci_vendor(adapter_path: &Path) -> io::Result<Option<String>> {
    for ancestor in fs::canonicalize(adapter_path)?.ancestors() {
        let vendor_path = ancestor.join("vendor");
        if vendor_path.is_file() && ancestor.join("device").is_file() {
            return normalized_sysfs_value(&vendor_path).map(Some);
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "smbus_tests.rs"]
mod tests;
