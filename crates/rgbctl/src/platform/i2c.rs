// SPDX-License-Identifier: GPL-2.0-or-later

//! Linux sysfs I2C adapter discovery and cooperative `flock` bus locking.

use crate::error::RetryDisposition;
use nix::errno::Errno;
use nix::fcntl::{FlockArg, flock};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub(crate) const SYSFS_I2C_DEVICES: &str = "/sys/bus/i2c/devices";
pub(crate) const DEV_ROOT: &str = "/dev";

#[derive(Debug, Error)]
pub(crate) enum I2cError {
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
    #[error("{label} was not found")]
    AdapterNotFound { label: &'static str },
    #[error("multiple {label}s matched: {}", format_paths(candidates))]
    AdapterAmbiguous {
        label: &'static str,
        candidates: Vec<PathBuf>,
    },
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
}

impl I2cError {
    pub(crate) fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::AdapterNotFound { .. } | Self::LockBusy { .. } => RetryDisposition::AfterDelay,
            Self::LockOpen { source, .. } if source.kind() == io::ErrorKind::NotFound => {
                RetryDisposition::AfterDelay
            }
            _ => RetryDisposition::Never,
        }
    }
}

fn lock_error(path: &Path, source: Errno) -> I2cError {
    if source == Errno::EAGAIN {
        I2cError::LockBusy {
            path: path.to_owned(),
            source,
        }
    } else {
        I2cError::LockFailed {
            path: path.to_owned(),
            source,
        }
    }
}

fn format_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Cooperative non-blocking exclusive lock on a `/dev/i2c-*` device node.
pub(crate) struct BusLock {
    _file: File,
}

impl BusLock {
    pub(crate) fn acquire(path: &Path) -> Result<Self, I2cError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|source| I2cError::LockOpen {
                path: path.to_owned(),
                source,
            })?;
        flock(file.as_raw_fd(), FlockArg::LockExclusiveNonblock)
            .map_err(|source| lock_error(path, source))?;
        Ok(Self { _file: file })
    }
}

/// Expected identity for one Linux I2C/SMBus adapter in sysfs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AdapterMatch {
    pub(crate) label: &'static str,
    pub(crate) name: &'static str,
    pub(crate) pci_vendor_id: &'static str,
    pub(crate) pci_device_id: &'static str,
}

impl AdapterMatch {
    fn matches(&self, adapter_path: &Path) -> io::Result<bool> {
        let Ok(name) = normalized_sysfs_value(&adapter_path.join("name")) else {
            return Ok(false);
        };
        if name != self.name {
            return Ok(false);
        }

        Ok(pci_identity(adapter_path)?
            == Some((self.pci_vendor_id.to_owned(), self.pci_device_id.to_owned())))
    }
}

pub(crate) fn find_i2c_adapter(
    sysfs_root: &Path,
    dev_root: &Path,
    expected: &AdapterMatch,
) -> Result<PathBuf, I2cError> {
    let mut candidates = Vec::new();

    let entries = fs::read_dir(sysfs_root).map_err(|source| I2cError::AdapterDirectory {
        path: sysfs_root.to_owned(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| I2cError::AdapterEntry {
            path: sysfs_root.to_owned(),
            source,
        })?;
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        let Some(bus_number) = file_name.strip_prefix("i2c-") else {
            continue;
        };
        if bus_number.parse::<u32>().is_err() {
            continue;
        }
        let adapter_path = entry.path();
        let matches =
            expected
                .matches(&adapter_path)
                .map_err(|source| I2cError::AdapterInspect {
                    path: adapter_path.clone(),
                    source,
                })?;
        if !matches {
            continue;
        }

        candidates.push(dev_root.join(file_name));
    }

    candidates.sort();
    match candidates.as_slice() {
        [candidate] => Ok(candidate.clone()),
        [] => Err(I2cError::AdapterNotFound {
            label: expected.label,
        }),
        _ => Err(I2cError::AdapterAmbiguous {
            label: expected.label,
            candidates,
        }),
    }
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
    use super::{AdapterMatch, BusLock, I2cError, find_i2c_adapter, lock_error};
    use crate::error::RetryDisposition;
    use nix::errno::Errno;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rgbctl-i2c-{}-{}-{name}",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn expected_adapter() -> AdapterMatch {
        AdapterMatch {
            label: "AMD FCH DIMM SMBus port",
            name: "smbus piix4 adapter port 0 at 0b00",
            pci_vendor_id: "0x1022",
            pci_device_id: "0x790b",
        }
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
    fn finds_unique_matching_adapter_across_sysfs_symlinks() {
        let root = temp_path("find-unique");
        let pci_root = root.join("devices");
        let bus_root = root.join("bus");
        fs::create_dir_all(&bus_root).unwrap();

        create_sysfs_adapter(
            &pci_root,
            &bus_root,
            "0000:00:14.0",
            "i2c-1",
            "SMBus PIIX4 adapter port 0 at 0b00",
            "0x1022",
            "0x790B",
        );
        create_sysfs_adapter(
            &pci_root,
            &bus_root,
            "0000:00:14.1",
            "i2c-2",
            "SMBus PIIX4 adapter port 2 at 0b00",
            "0x1022",
            "0x790b",
        );
        create_sysfs_adapter(
            &pci_root,
            &bus_root,
            "0000:01:00.0",
            "i2c-3",
            "SMBus PIIX4 adapter port 0 at 0b00",
            "0x10de",
            "0x1234",
        );
        fs::create_dir(bus_root.join("1-0071")).unwrap();
        fs::create_dir(bus_root.join("i2c-notanumber")).unwrap();

        let path = find_i2c_adapter(&bus_root, Path::new("/dev"), &expected_adapter()).unwrap();
        assert_eq!(path, PathBuf::from("/dev/i2c-1"));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reports_missing_adapter_as_retryable() {
        let root = temp_path("find-none");
        let pci_root = root.join("devices");
        let bus_root = root.join("bus");
        fs::create_dir_all(&bus_root).unwrap();

        create_sysfs_adapter(
            &pci_root,
            &bus_root,
            "0000:00:14.0",
            "i2c-0",
            "unrelated adapter",
            "0x1022",
            "0x790b",
        );

        let error =
            find_i2c_adapter(&bus_root, Path::new("/dev"), &expected_adapter()).unwrap_err();
        assert!(matches!(error, I2cError::AdapterNotFound { .. }));
        assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_ambiguous_matching_adapters_without_retry() {
        let root = temp_path("find-ambiguous");
        let pci_root = root.join("devices");
        let bus_root = root.join("bus");
        fs::create_dir_all(&bus_root).unwrap();

        for (slot, bus) in [("0000:00:14.0", "i2c-1"), ("0000:00:14.1", "i2c-4")] {
            create_sysfs_adapter(
                &pci_root,
                &bus_root,
                slot,
                bus,
                "SMBus PIIX4 adapter port 0 at 0b00",
                "0x1022",
                "0x790b",
            );
        }

        let error =
            find_i2c_adapter(&bus_root, Path::new("/dev"), &expected_adapter()).unwrap_err();
        assert!(matches!(
            error,
            I2cError::AdapterAmbiguous { ref candidates, .. }
                if candidates == &[PathBuf::from("/dev/i2c-1"), PathBuf::from("/dev/i2c-4")]
        ));
        assert_eq!(error.retry_disposition(), RetryDisposition::Never);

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
        assert!(matches!(error, I2cError::LockBusy { .. }));
        assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);
        drop(first);
        assert!(BusLock::acquire(&path).is_ok());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn only_explicit_pre_access_conditions_are_retryable() {
        assert_eq!(
            I2cError::AdapterNotFound { label: "adapter" }.retry_disposition(),
            RetryDisposition::AfterDelay
        );
        assert_eq!(
            I2cError::LockOpen {
                path: PathBuf::from("/dev/i2c-1"),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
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
