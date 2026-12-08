//! Layered, driver-agnostic error type and conservative retry classification.

use crate::bus::smbus::SmbusError;
use std::error::Error as StdError;
use thiserror::Error as ThisError;

pub(crate) type BoxError = Box<dyn StdError + Send + Sync + 'static>;

/// Whether a caller may automatically retry an operation after a delay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RetryDisposition {
    /// Do not retry automatically.
    Never,
    /// The failure occurred before hardware I/O and may be temporary.
    AfterDelay,
}

/// Layered controller or bus failure preserving retry guidance and full source chains.
#[derive(Debug, ThisError)]
#[non_exhaustive]
pub enum Error {
    /// SMBus adapter discovery, cooperative locking, or target open failure.
    #[error(transparent)]
    Smbus(#[from] SmbusError),
    /// No discovered devices matched the requested target selector.
    #[error("no discovered devices matched target {selector:?}")]
    NoMatchingDevices {
        /// Target selector string that matched zero devices.
        selector: String,
    },
    /// A matched device rejected the requested lighting mode during preflight validation.
    #[error("{id}: unsupported lighting mode")]
    UnsupportedMode {
        /// Device instance ID.
        id: String,
        /// Driver-specific mode parse error.
        #[source]
        source: BoxError,
    },
    /// Applying a validated lighting mode to a device failed.
    #[error(
        "{id}: mode application failed (after {completed_devices}/{total_devices} completed devices)"
    )]
    Apply {
        /// Device instance ID.
        id: String,
        /// Number of earlier devices in the batch that already completed before this failure.
        completed_devices: usize,
        /// Total number of matched devices in the batch.
        total_devices: usize,
        /// Driver-specific hardware write error.
        #[source]
        source: BoxError,
    },
}

impl Error {
    /// Returns whether this failure occurred strictly before hardware I/O and
    /// may safely be retried after a short delay (for example by `systemd`).
    pub fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::Smbus(error) => error.retry_disposition(),
            Self::NoMatchingDevices { .. } | Self::UnsupportedMode { .. } | Self::Apply { .. } => {
                RetryDisposition::Never
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, RetryDisposition};
    use crate::bus::smbus::SmbusError;
    use std::error::Error as StdError;
    use std::io;

    #[test]
    fn delegates_retry_policy_from_smbus_and_preserves_device_source_chain() {
        let bus_error: Error = SmbusError::NoAdapterFound.into();
        assert_eq!(bus_error.retry_disposition(), RetryDisposition::AfterDelay);

        let apply_error = Error::Apply {
            id: "dram-1".to_owned(),
            completed_devices: 1,
            total_devices: 2,
            source: Box::new(io::Error::other("injected failure")),
        };
        assert_eq!(apply_error.retry_disposition(), RetryDisposition::Never);
        assert_eq!(
            apply_error.to_string(),
            "dram-1: mode application failed (after 1/2 completed devices)"
        );
        assert_eq!(
            apply_error.source().unwrap().to_string(),
            "injected failure"
        );
    }
}
