// SPDX-License-Identifier: GPL-2.0-or-later

//! Driver-agnostic error classification and retry policy for controller access.

use crate::model::DeviceId;
use std::error::Error as StdError;
use thiserror::Error as ThisError;

pub(crate) type BoxError = Box<dyn StdError + Send + Sync + 'static>;

/// Stable classification for controller failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// No allowlisted hardware profile matched this machine and device.
    UnsupportedHardware,
    /// Host discovery, transport discovery, or exclusive bus locking failed.
    Platform,
    /// Opening the selected hardware driver failed.
    DriverOpen,
    /// Hardware verification failed without intentionally changing lighting state.
    Verification,
    /// The selected driver does not support the requested mode.
    UnsupportedMode,
    /// Applying a requested mode failed and may have made partial progress.
    Apply,
}

impl ErrorKind {
    const fn context(self) -> &'static str {
        match self {
            Self::UnsupportedHardware => "no allowlisted hardware profile matched",
            Self::Platform => "platform access failed",
            Self::DriverOpen => "driver open failed",
            Self::Verification => "verification failed",
            Self::UnsupportedMode => "mode is not supported by this hardware",
            Self::Apply => "mode application failed",
        }
    }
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

/// A controller failure with stable classification, retry guidance, and full source chain.
#[derive(Debug, ThisError)]
#[error("device {device_id}: {}", kind.context())]
pub struct Error {
    device_id: DeviceId,
    kind: ErrorKind,
    retry: RetryDisposition,
    #[source]
    source: BoxError,
}

impl Error {
    pub(crate) fn new(
        device_id: DeviceId,
        kind: ErrorKind,
        retry: RetryDisposition,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self::from_boxed(device_id, kind, retry, Box::new(source))
    }

    pub(crate) fn from_boxed(
        device_id: DeviceId,
        kind: ErrorKind,
        retry: RetryDisposition,
        source: BoxError,
    ) -> Self {
        Self {
            device_id,
            kind,
            retry,
            source,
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
    /// retryable. Verification and mode-application errors are never marked
    /// retryable.
    pub const fn retry_disposition(&self) -> RetryDisposition {
        self.retry
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, ErrorKind, RetryDisposition};
    use crate::model::DeviceId;
    use std::error::Error as StdError;
    use std::io;

    #[test]
    fn preserves_context_retry_policy_and_source_chain() {
        let inner = io::Error::other("injected failure");
        let error = Error::new(
            DeviceId::Dram,
            ErrorKind::Platform,
            RetryDisposition::AfterDelay,
            inner,
        );

        assert_eq!(error.device_id(), DeviceId::Dram);
        assert_eq!(error.kind(), ErrorKind::Platform);
        assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);
        assert_eq!(error.to_string(), "device dram: platform access failed");
        assert_eq!(error.source().unwrap().to_string(), "injected failure");
    }
}
