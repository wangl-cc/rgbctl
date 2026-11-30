// SPDX-License-Identifier: GPL-2.0-or-later

//! Stable user-facing logical device identifiers and lighting modes.

use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Stable identifier for a logical RGB device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DeviceId {
    /// Allowlisted DRAM RGB controllers.
    Dram,
}

impl DeviceId {
    /// Returns the canonical lowercase CLI name of this device.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dram => "dram",
        }
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Returned when a logical device identifier is unsupported.
#[derive(Debug, Eq, Error, PartialEq)]
#[error("unsupported device {0:?}; supported devices: dram")]
pub struct ParseDeviceIdError(String);

impl FromStr for DeviceId {
    type Err = ParseDeviceIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "dram" => Ok(Self::Dram),
            _ => Err(ParseDeviceIdError(value.to_owned())),
        }
    }
}

/// Requested lighting mode for a logical RGB device.
///
/// Drivers declare which modes they support and reject unsupported modes before
/// performing hardware writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Mode {
    /// Disable lighting.
    Off,
    /// Apply the controller's rainbow effect.
    Rainbow,
}

impl Mode {
    /// Returns the canonical lowercase CLI name of this mode.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Rainbow => "rainbow",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Returned when a requested lighting mode name is not recognized.
#[derive(Debug, Eq, Error, PartialEq)]
#[error("unsupported mode {0:?}; supported modes: off, rainbow")]
pub struct ParseModeError(String);

impl FromStr for Mode {
    type Err = ParseModeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "rainbow" => Ok(Self::Rainbow),
            _ => Err(ParseModeError(value.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceId, Mode};

    #[test]
    fn parses_and_formats_supported_devices_and_modes() {
        assert_eq!("dram".parse(), Ok(DeviceId::Dram));
        assert_eq!(DeviceId::Dram.to_string(), "dram");

        assert_eq!("off".parse(), Ok(Mode::Off));
        assert_eq!(Mode::Off.to_string(), "off");

        assert_eq!("rainbow".parse(), Ok(Mode::Rainbow));
        assert_eq!(Mode::Rainbow.to_string(), "rainbow");
    }

    #[test]
    fn rejects_unknown_devices_and_modes() {
        assert!("gpu".parse::<DeviceId>().is_err());
        assert!("".parse::<DeviceId>().is_err());
        assert!("on".parse::<Mode>().is_err());
        assert!("static".parse::<Mode>().is_err());
    }
}
