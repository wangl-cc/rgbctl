// SPDX-License-Identifier: GPL-2.0-or-later

//! Driver-agnostic error classification and retry policy.

use std::error::Error as StdError;
use thiserror::Error as ThisError;

pub(crate) type BoxError = Box<dyn StdError + Send + Sync + 'static>;

/// Stable classification for RGB controller and discovery failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Bus discovery, permissions, or exclusive bus locking failed.
    Bus,
    /// No matching devices were found for the requested selector.
    NoMatchingDevices,
    /// Hardware verification failed without intentionally changing lighting state.
    Verification,
    /// The target device does not support or could not parse the requested mode.
    UnsupportedMode,
    /// Applying a mode failed and may have left partial state.
    Apply,
}

impl ErrorKind {
    const fn context(self) -> &'static str {
        match self {
            Self::Bus => "bus access failed",
            Self::NoMatchingDevices => "no matching RGB devices found",
            Self::Verification => "device verification failed",
            Self::UnsupportedMode => "unsupported lighting mode",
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
    /// The failure occurred before hardware I/O and may be temporary.
    AfterDelay,
}

/// A controller failure with stable classification, target context, retry guidance,
/// and full underlying source chain.
#[derive(Debug, ThisError)]
#[error("{target}: {}", kind.context())]
pub struct Error {
    target: String,
    kind: ErrorKind,
    retry: RetryDisposition,
    #[source]
    source: BoxError,
}

impl Error {
    pub(crate) fn new(
        target: impl Into<String>,
        kind: ErrorKind,
        retry: RetryDisposition,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self::from_boxed(target, kind, retry, Box::new(source))
    }

    pub(crate) fn from_boxed(
        target: impl Into<String>,
        kind: ErrorKind,
        retry: RetryDisposition,
        source: BoxError,
    ) -> Self {
        Self {
            target: target.into(),
            kind,
            retry,
            source,
        }
    }

    /// Returns the target selector or device identifier associated with the failure.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Returns the stable failure classification.
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the conservative automatic-retry recommendation.
    ///
    /// Only explicitly temporary pre-access conditions (such as missing SMBus
    /// adapters/device nodes or busy `flock`) are marked retryable.
    pub const fn retry_disposition(&self) -> RetryDisposition {
        self.retry
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, ErrorKind, RetryDisposition};
    use std::error::Error as StdError;
    use std::io;

    #[test]
    fn preserves_target_kind_retry_and_source_chain() {
        let error = Error::new(
            "dram/0",
            ErrorKind::Bus,
            RetryDisposition::AfterDelay,
            io::Error::other("injected failure"),
        );

        assert_eq!(error.target(), "dram/0");
        assert_eq!(error.kind(), ErrorKind::Bus);
        assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);
        assert_eq!(error.to_string(), "dram/0: bus access failed");
        assert_eq!(error.source().unwrap().to_string(), "injected failure");
    }
}
