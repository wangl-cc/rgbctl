// SPDX-License-Identifier: GPL-2.0-or-later

//! High-level controller orchestration across catalog selection and drivers.

use crate::catalog::{PROFILES, select_profile};
use crate::drivers::Driver;
use crate::error::{Error, ErrorKind, RetryDisposition};
use crate::model::{DeviceId, Mode};
use crate::platform::dmi::{DMI_ID_ROOT, HostDmi};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
#[error(
    "mode {requested:?} is not supported; supported modes: {}",
    format_modes(supported)
)]
struct UnsupportedModeError {
    requested: Mode,
    supported: &'static [Mode],
}

fn format_modes(modes: &[Mode]) -> String {
    modes
        .iter()
        .map(|mode| mode.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Exclusive handle to one allowlisted logical RGB device.
pub struct DeviceController {
    device_id: DeviceId,
    profile_id: &'static str,
    driver: Box<dyn Driver>,
}

impl DeviceController {
    /// Matches an allowlisted profile for this host, acquires transport resources,
    /// and opens the corresponding hardware driver.
    pub fn open(device_id: DeviceId) -> Result<Self, Error> {
        let host = HostDmi::read(Path::new(DMI_ID_ROOT)).map_err(|source| {
            Error::new(
                device_id,
                ErrorKind::Platform,
                RetryDisposition::Never,
                source,
            )
        })?;
        let profile = select_profile(PROFILES, &host, device_id).map_err(|source| {
            Error::new(
                device_id,
                ErrorKind::UnsupportedHardware,
                RetryDisposition::Never,
                source,
            )
        })?;
        let driver = profile.driver.open(device_id)?;
        Ok(Self {
            device_id,
            profile_id: profile.id,
            driver,
        })
    }

    /// Returns the logical device managed by this controller.
    pub const fn device_id(&self) -> DeviceId {
        self.device_id
    }

    /// Returns the matched allowlist profile identifier.
    pub const fn profile_id(&self) -> &'static str {
        self.profile_id
    }

    /// Returns the discovered OS transport device path.
    pub fn path(&self) -> &Path {
        self.driver.transport_path()
    }

    /// Describes the fixed hardware targets controlled by this handle.
    pub fn target_label(&self) -> String {
        self.driver.target_label()
    }

    /// Returns the lighting modes supported by the opened driver.
    pub fn supported_modes(&self) -> &'static [Mode] {
        self.driver.supported_modes()
    }

    /// Verifies target compatibility without intentionally changing lighting state.
    pub fn verify(&mut self) -> Result<(), Error> {
        self.driver.verify().map_err(|source| {
            Error::from_boxed(
                self.device_id,
                ErrorKind::Verification,
                RetryDisposition::Never,
                source,
            )
        })
    }

    /// Verifies target compatibility and applies the requested lighting mode.
    pub fn apply(&mut self, mode: Mode) -> Result<(), Error> {
        let supported = self.driver.supported_modes();
        if !supported.contains(&mode) {
            return Err(Error::new(
                self.device_id,
                ErrorKind::UnsupportedMode,
                RetryDisposition::Never,
                UnsupportedModeError {
                    requested: mode,
                    supported,
                },
            ));
        }

        self.driver.apply(mode).map_err(|source| {
            Error::from_boxed(
                self.device_id,
                ErrorKind::Apply,
                RetryDisposition::Never,
                source,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceController;
    use crate::drivers::Driver;
    use crate::error::{BoxError, ErrorKind, RetryDisposition};
    use crate::model::{DeviceId, Mode};
    use std::path::Path;

    struct OffOnlyDriver {
        apply_called: bool,
    }

    impl Driver for OffOnlyDriver {
        fn transport_path(&self) -> &Path {
            Path::new("/dev/mock-i2c")
        }

        fn target_label(&self) -> String {
            "Mock 0x01".to_owned()
        }

        fn supported_modes(&self) -> &'static [Mode] {
            &[Mode::Off]
        }

        fn verify(&mut self) -> Result<(), BoxError> {
            Ok(())
        }

        fn apply(&mut self, _mode: Mode) -> Result<(), BoxError> {
            self.apply_called = true;
            Ok(())
        }
    }

    #[test]
    fn rejects_mode_unsupported_by_driver_before_driver_apply() {
        let mut controller = DeviceController {
            device_id: DeviceId::Dram,
            profile_id: "mock-profile",
            driver: Box::new(OffOnlyDriver {
                apply_called: false,
            }),
        };

        let error = controller.apply(Mode::Rainbow).unwrap_err();
        assert_eq!(error.device_id(), DeviceId::Dram);
        assert_eq!(error.kind(), ErrorKind::UnsupportedMode);
        assert_eq!(error.retry_disposition(), RetryDisposition::Never);
        assert_eq!(controller.profile_id(), "mock-profile");
        assert_eq!(controller.supported_modes(), &[Mode::Off]);
    }
}
