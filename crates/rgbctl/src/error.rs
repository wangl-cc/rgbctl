//! Driver-agnostic error type and conservative retry classification.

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

/// Controller or bus failure carrying target context, retry guidance, and full source chain.
#[derive(Debug, ThisError)]
#[error("{context}")]
pub struct Error {
    context: String,
    retry: RetryDisposition,
    #[source]
    source: BoxError,
}

impl Error {
    pub(crate) fn new(
        context: impl Into<String>,
        retry: RetryDisposition,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        Self::from_boxed(context, retry, Box::new(source))
    }

    pub(crate) fn from_boxed(
        context: impl Into<String>,
        retry: RetryDisposition,
        source: BoxError,
    ) -> Self {
        Self {
            context: context.into(),
            retry,
            source,
        }
    }

    /// Returns whether this failure occurred strictly before hardware I/O and
    /// may safely be retried after a short delay (for example by `systemd`).
    pub const fn retry_disposition(&self) -> RetryDisposition {
        self.retry
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, RetryDisposition};
    use std::error::Error as StdError;
    use std::io;

    #[test]
    fn preserves_context_retry_policy_and_source_chain() {
        let error = Error::new(
            "dram/1: bus access failed",
            RetryDisposition::AfterDelay,
            io::Error::other("injected failure"),
        );

        assert_eq!(error.retry_disposition(), RetryDisposition::AfterDelay);
        assert_eq!(error.to_string(), "dram/1: bus access failed");
        assert_eq!(error.source().unwrap().to_string(), "injected failure");
    }
}
