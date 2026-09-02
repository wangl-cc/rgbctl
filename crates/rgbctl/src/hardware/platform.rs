// SPDX-License-Identifier: GPL-2.0-or-later

//! Linux sysfs discovery for one explicitly allowed I2C adapter.

use super::RetryDisposition;
use nix::errno::Errno;
use nix::fcntl::{FlockArg, flock};
use std::fs;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub(super) const SYSFS_I2C_DEVICES: &str = "/sys/bus/i2c/devices";
pub(super) const DEV_ROOT: &str = "/dev";
pub(super) const DMI_ID_ROOT: &str = "/sys/class/dmi/id";

#[derive(Debug, Error)]
pub(super) enum PlatformError {
    #[error("cannot read DMI field {}", path.display())]
    DmiRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("hardware profile mismatch for DMI {field}: got {actual:?}, expected {expected:?}")]
    DmiMismatch {
        field: &'static str,
        actual: String,
        expected: &'static str,
    },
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

fn lock_error(path: &Path, source: Errno) -> PlatformError {
    if source == Errno::EAGAIN {
        PlatformError::LockBusy {
            path: path.to_owned(),
            source,
        }
    } else {
        PlatformError::LockFailed {
            path: path.to_owned(),
            source,
        }
    }
}

impl PlatformError {
    pub(super) fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::AdapterNotFound { .. } | Self::LockBusy { .. } => RetryDisposition::AfterDelay,
            Self::LockOpen { source, .. } if source.kind() == io::ErrorKind::NotFound => {
                RetryDisposition::AfterDelay
            }
            _ => RetryDisposition::Never,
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

pub(super) struct DmiMatch {
    pub(super) board_vendor: &'static str,
    pub(super) board_name: &'static str,
    pub(super) board_version: &'static str,
    pub(super) product_name: &'static str,
}

impl DmiMatch {
    pub(super) fn verify(&self, dmi_root: &Path) -> Result<(), PlatformError> {
        for (field, expected) in [
            ("board_vendor", self.board_vendor),
            ("board_name", self.board_name),
            ("board_version", self.board_version),
            ("product_name", self.product_name),
        ] {
            let path = dmi_root.join(field);
            let actual = fs::read_to_string(&path).map_err(|source| PlatformError::DmiRead {
                path: path.clone(),
                source,
            })?;
            let actual = actual.trim();
            if actual != expected {
                return Err(PlatformError::DmiMismatch {
                    field,
                    actual: actual.to_owned(),
                    expected,
                });
            }
        }
        Ok(())
    }
}

pub(super) struct BusLock {
    _file: File,
}

impl BusLock {
    pub(super) fn acquire(path: &Path) -> Result<Self, PlatformError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|source| PlatformError::LockOpen {
                path: path.to_owned(),
                source,
            })?;
        flock(file.as_raw_fd(), FlockArg::LockExclusiveNonblock)
            .map_err(|source| lock_error(path, source))?;
        Ok(Self { _file: file })
    }
}

pub(super) struct AdapterMatch {
    pub(super) label: &'static str,
    pub(super) name: &'static str,
    pub(super) pci_vendor_id: &'static str,
    pub(super) pci_device_id: &'static str,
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

pub(super) fn find_i2c_adapter(
    sysfs_root: &Path,
    dev_root: &Path,
    expected: &AdapterMatch,
) -> Result<PathBuf, PlatformError> {
    let mut candidates = Vec::new();

    let entries = fs::read_dir(sysfs_root).map_err(|source| PlatformError::AdapterDirectory {
        path: sysfs_root.to_owned(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| PlatformError::AdapterEntry {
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
                .map_err(|source| PlatformError::AdapterInspect {
                    path: adapter_path.clone(),
                    source,
                })?;
        if !matches {
            continue;
        }

        candidates.push(dev_root.join(file_name));
    }

    match candidates.as_slice() {
        [candidate] => Ok(candidate.clone()),
        [] => Err(PlatformError::AdapterNotFound {
            label: expected.label,
        }),
        _ => Err(PlatformError::AdapterAmbiguous {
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
    use super::{BusLock, DmiMatch, PlatformError, lock_error};
    use crate::hardware::RetryDisposition;
    use nix::errno::Errno;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rgbctl-{}-{}-{name}",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn test_dmi() -> DmiMatch {
        DmiMatch {
            board_vendor: "vendor",
            board_name: "board",
            board_version: "version",
            product_name: "product",
        }
    }

    fn write_dmi(root: &Path) {
        fs::create_dir(root).unwrap();
        for (field, value) in [
            ("board_vendor", "vendor"),
            ("board_name", "board"),
            ("board_version", "version"),
            ("product_name", "product"),
        ] {
            fs::write(root.join(field), format!("{value}\n")).unwrap();
        }
    }

    #[test]
    fn dmi_requires_every_exact_field() {
        let root = temp_path("dmi");
        write_dmi(&root);
        assert!(test_dmi().verify(&root).is_ok());

        fs::write(root.join("board_name"), "another-board\n").unwrap();
        assert!(matches!(
            test_dmi().verify(&root),
            Err(PlatformError::DmiMismatch {
                field: "board_name",
                actual,
                expected: "board",
            }) if actual == "another-board"
        ));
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
        assert!(matches!(error, PlatformError::LockBusy { .. }));
        assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);
        drop(first);
        assert!(BusLock::acquire(&path).is_ok());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn only_explicit_pre_access_conditions_are_retryable() {
        assert_eq!(
            PlatformError::AdapterNotFound { label: "adapter" }.retry_disposition(),
            RetryDisposition::AfterDelay
        );
        assert_eq!(
            PlatformError::LockOpen {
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
        assert_eq!(
            PlatformError::DmiMismatch {
                field: "board_name",
                actual: "other".to_owned(),
                expected: "board",
            }
            .retry_disposition(),
            RetryDisposition::Never
        );
    }
}
