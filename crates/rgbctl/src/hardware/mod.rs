// SPDX-License-Identifier: GPL-2.0-or-later

//! Selection and access boundary for allowlisted DRAM RGB hardware.
//!
//! The current profile selects one DMI identity, one adapter, and one ENE
//! backend. Unknown or ambiguous hardware is rejected before a controller is
//! opened. Bus locking is cooperative with other `rgbctl` processes.

mod ene;
mod platform;
mod profile;

use crate::domain::{DeviceId, State};
use ene::EneBackend;
use profile::CURRENT_PROFILE;
use std::path::Path;
use thiserror::Error as ThisError;

/// Stable classification for controller failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Platform discovery, hardware-profile validation, or bus locking failed.
    Platform,
    /// The selected backend could not be opened.
    BackendOpen,
    /// Device verification failed without intentionally changing state.
    Verification,
    /// Applying a requested state failed and may have made partial progress.
    Apply,
}

/// Whether a caller may automatically retry an operation after a delay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RetryDisposition {
    /// Do not retry automatically.
    Never,
    /// The failure occurred before controller I/O and may be temporary.
    AfterDelay,
}

/// Progress completed before an apply operation failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApplyProgress {
    completed_targets: usize,
    total_targets: usize,
    completed_registers: usize,
    total_registers: usize,
}

impl ApplyProgress {
    /// Returns how many targets were fully updated.
    pub const fn completed_targets(self) -> usize {
        self.completed_targets
    }

    /// Returns the total number of targets in the operation.
    pub const fn total_targets(self) -> usize {
        self.total_targets
    }

    /// Returns how many register updates completed on the current target.
    pub const fn completed_registers(self) -> usize {
        self.completed_registers
    }

    /// Returns the total number of register updates for the current target.
    pub const fn total_registers(self) -> usize {
        self.total_registers
    }
}

impl ErrorKind {
    const fn context(self) -> &'static str {
        match self {
            Self::Platform => "platform access failed",
            Self::BackendOpen => "backend open failed",
            Self::Verification => "verification failed",
            Self::Apply => "state application failed",
        }
    }
}

#[derive(Debug, ThisError)]
enum ErrorSource {
    #[error(transparent)]
    Platform(#[from] platform::PlatformError),
    #[error(transparent)]
    Ene(#[from] ene::EneError),
    #[error(transparent)]
    Apply(#[from] ene::ApplyError),
}

/// A controller failure with a stable device and operation classification.
#[derive(Debug, ThisError)]
#[error("device {device_id}: {}", kind.context())]
pub struct Error {
    device_id: DeviceId,
    kind: ErrorKind,
    #[source]
    source: ErrorSource,
}

impl Error {
    fn new(device_id: DeviceId, kind: ErrorKind, source: impl Into<ErrorSource>) -> Self {
        Self {
            device_id,
            kind,
            source: source.into(),
        }
    }

    /// Returns the logical device associated with the failure.
    pub const fn device_id(&self) -> DeviceId {
        self.device_id
    }

    /// Returns the stable failure classification.
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the library's conservative automatic-retry recommendation.
    ///
    /// Only explicitly temporary failures before controller I/O are marked
    /// retryable. Verification and state-application errors are never marked
    /// retryable, even when they report no completed state writes.
    pub fn retry_disposition(&self) -> RetryDisposition {
        match &self.source {
            ErrorSource::Platform(source) => source.retry_disposition(),
            ErrorSource::Ene(_) | ErrorSource::Apply(_) => RetryDisposition::Never,
        }
    }

    /// Returns completed write progress when state application failed mid-write.
    ///
    /// An apply error with no progress report failed during preflight, before
    /// any intentional write was attempted.
    pub fn apply_progress(&self) -> Option<ApplyProgress> {
        let ErrorSource::Apply(ene::ApplyError::Write {
            completed_targets,
            total_targets,
            completed_registers,
            total_registers,
            ..
        }) = &self.source
        else {
            return None;
        };

        Some(ApplyProgress {
            completed_targets: *completed_targets,
            total_targets: *total_targets,
            completed_registers: *completed_registers,
            total_registers: *total_registers,
        })
    }
}

/// Cooperative exclusive access to one allowlisted logical RGB device.
pub struct DeviceController {
    device_id: DeviceId,
    backend: EneBackend,
    _bus_lock: platform::BusLock,
}

impl DeviceController {
    /// Matches the machine profile, locks its bus, and opens the fixed backend.
    pub fn open(requested_device_id: DeviceId) -> Result<Self, Error> {
        let device_id = match requested_device_id {
            DeviceId::Dram => CURRENT_PROFILE.device_id,
        };
        CURRENT_PROFILE
            .dmi
            .verify(Path::new(platform::DMI_ID_ROOT))
            .map_err(|source| Error::new(device_id, ErrorKind::Platform, source))?;
        let path = platform::find_i2c_adapter(
            Path::new(platform::SYSFS_I2C_DEVICES),
            Path::new(platform::DEV_ROOT),
            &CURRENT_PROFILE.adapter,
        )
        .map_err(|source| Error::new(device_id, ErrorKind::Platform, source))?;
        let bus_lock = platform::BusLock::acquire(&path)
            .map_err(|source| Error::new(device_id, ErrorKind::Platform, source))?;
        let backend = EneBackend::open(path, &CURRENT_PROFILE.ene_addresses)
            .map_err(|source| Error::new(device_id, ErrorKind::BackendOpen, source))?;
        Ok(Self {
            device_id,
            backend,
            _bus_lock: bus_lock,
        })
    }

    /// Returns the dynamically discovered I2C device path.
    pub fn path(&self) -> &Path {
        self.backend.path()
    }

    /// Describes the fixed hardware targets controlled by this handle.
    pub fn target_label(&self) -> String {
        self.backend.target_label()
    }

    /// Verifies every fixed target without changing its lighting state.
    ///
    /// The compatibility check selects internal ENE registers for readback,
    /// but does not write the command-value register used to change state.
    pub fn verify(&mut self) -> Result<(), Error> {
        self.backend
            .verify()
            .map_err(|source| Error::new(self.device_id, ErrorKind::Verification, source))
    }

    /// Verifies all targets, then applies a complete desired state.
    pub fn apply(&mut self, state: State) -> Result<(), Error> {
        self.backend
            .apply(state)
            .map_err(|source| Error::new(self.device_id, ErrorKind::Apply, source))
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, ErrorKind, RetryDisposition};
    use crate::DeviceId;
    use crate::hardware::ene::{ApplyError, EneError};
    use crate::hardware::platform::PlatformError;
    use std::error::Error as StdError;
    use std::io;
    use std::path::PathBuf;

    #[test]
    fn public_error_separates_stable_context_from_its_source_chain() {
        let error = Error::new(
            DeviceId::Dram,
            ErrorKind::Platform,
            PlatformError::DmiRead {
                path: PathBuf::from("/sys/example"),
                source: io::Error::other("injected failure"),
            },
        );

        assert_eq!(error.device_id(), DeviceId::Dram);
        assert_eq!(error.kind(), ErrorKind::Platform);
        assert_eq!(error.to_string(), "device dram: platform access failed");

        let platform = error.source().unwrap();
        assert_eq!(platform.to_string(), "cannot read DMI field /sys/example");
        assert_eq!(platform.source().unwrap().to_string(), "injected failure");
        assert_eq!(error.retry_disposition(), RetryDisposition::Never);
    }

    #[test]
    fn public_error_exposes_retryable_pre_access_failure() {
        let error = Error::new(
            DeviceId::Dram,
            ErrorKind::Platform,
            PlatformError::AdapterNotFound { label: "adapter" },
        );

        assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);
    }

    #[test]
    fn public_error_exposes_partial_apply_progress_without_backend_types() {
        let error = Error::new(
            DeviceId::Dram,
            ErrorKind::Apply,
            ApplyError::Write {
                completed_targets: 1,
                total_targets: 2,
                completed_registers: 3,
                total_registers: 4,
                source: EneError::SignatureMismatch {
                    address: 0x73,
                    register: 0xA4,
                    actual: 0xFF,
                    expected: 0x04,
                },
            },
        );

        let progress = error.apply_progress().unwrap();
        assert_eq!(progress.completed_targets(), 1);
        assert_eq!(progress.total_targets(), 2);
        assert_eq!(progress.completed_registers(), 3);
        assert_eq!(progress.total_registers(), 4);
    }
}
