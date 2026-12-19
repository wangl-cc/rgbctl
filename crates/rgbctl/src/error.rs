//! Layered, driver-agnostic error type and conservative retry classification.

use std::{error::Error as StdError, sync::Arc};

use thiserror::Error as ThisError;

use crate::{bus::smbus::SmbusError, device::DeviceId};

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

/// Bus discovery, locking, or open failure that prevented device discovery.
///
/// The underlying transport error is deliberately opaque. Use the message, the
/// source chain, and [`Error::retry_disposition`] to report or handle it.
#[derive(Debug, ThisError)]
#[error(transparent)]
pub struct DiscoveryError(SmbusError);

/// Layered controller or bus failure preserving retry guidance and full source chains.
///
/// Messages do not name the affected device. Variants that concern one device
/// carry its [`DeviceId`], which callers should include when reporting the error.
#[derive(Debug, ThisError)]
#[non_exhaustive]
pub enum Error {
    /// Discovery stopped before it could return any device.
    #[error(transparent)]
    Discovery(DiscoveryError),
    /// A selected device cannot be controlled, so no lighting was changed.
    #[error("device is unavailable; no lighting was changed")]
    Unavailable {
        /// Hardware identity of the device.
        id: DeviceId,
        /// Driver-specific cause recorded during discovery.
        #[source]
        source: Arc<dyn StdError + Send + Sync + 'static>,
    },
    /// A device rejected the requested lighting mode during preflight validation.
    #[error("unsupported lighting mode")]
    UnsupportedMode {
        /// Hardware identity of the device.
        id: DeviceId,
        /// Driver-specific mode parse error.
        #[source]
        source: BoxError,
    },
    /// Applying a validated lighting mode to a device failed.
    #[error(
        "mode application failed (after {completed_devices}/{total_devices} completed devices)"
    )]
    Apply {
        /// Hardware identity of the device that failed.
        id: DeviceId,
        /// Number of earlier devices in the batch that already completed before this failure.
        completed_devices: usize,
        /// Total number of matching devices in the batch.
        total_devices: usize,
        /// Driver-specific hardware write error.
        #[source]
        source: BoxError,
    },
}

impl From<SmbusError> for Error {
    fn from(error: SmbusError) -> Self {
        Self::Discovery(DiscoveryError(error))
    }
}

impl Error {
    /// Returns whether this failure occurred strictly before hardware I/O and
    /// may safely be retried after a short delay.
    pub fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::Discovery(DiscoveryError(error)) => error.retry_disposition(),
            Self::Unavailable { .. } | Self::UnsupportedMode { .. } | Self::Apply { .. } => {
                RetryDisposition::Never
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{error::Error as StdError, io};

    use super::{Error, RetryDisposition};
    use crate::{
        bus::smbus::SmbusError,
        device::{DeviceId, DeviceType},
    };

    #[test]
    fn opaque_discovery_error_keeps_the_transport_message_and_cause() {
        let error = Error::from(SmbusError::LockOpen {
            path: "/dev/i2c-1".into(),
            source: io::Error::other("injected failure"),
        });
        assert_eq!(error.to_string(), "cannot open /dev/i2c-1 for locking");
        assert_eq!(error.source().unwrap().to_string(), "injected failure");
        assert_eq!(error.retry_disposition(), RetryDisposition::Never);
    }

    #[test]
    fn delegates_retry_policy_from_smbus_and_preserves_device_source_chain() {
        let bus_error: Error = SmbusError::NoAdapterFound.into();
        assert_eq!(bus_error.retry_disposition(), RetryDisposition::AfterDelay);

        let apply_error = Error::Apply {
            id: DeviceId {
                device_type: DeviceType::Dram,
                suffix: "1".to_owned(),
            },
            completed_devices: 1,
            total_devices: 2,
            source: Box::new(io::Error::other("injected failure")),
        };
        assert_eq!(apply_error.retry_disposition(), RetryDisposition::Never);
        assert_eq!(
            apply_error.to_string(),
            "mode application failed (after 1/2 completed devices)"
        );
        assert_eq!(
            apply_error.source().unwrap().to_string(),
            "injected failure"
        );
    }
}
