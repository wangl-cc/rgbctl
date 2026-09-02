// SPDX-License-Identifier: GPL-2.0-or-later

//! Stable user-facing identifiers and desired RGB states.

use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Stable identifier for a logical RGB device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceId {
    /// The allowlisted pair of DRAM RGB controllers.
    Dram,
}

impl fmt::Display for DeviceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dram => formatter.write_str("dram"),
        }
    }
}

/// Returned when a logical device identifier is unsupported.
#[derive(Debug, Eq, Error, PartialEq)]
#[error("unsupported device {0:?}; supported device: dram")]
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

/// Complete state supported by a logical RGB device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// Disable lighting.
    Off,
    /// Apply the allowlisted rainbow effect.
    Rainbow,
}

impl fmt::Display for State {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => formatter.write_str("off"),
            Self::Rainbow => formatter.write_str("rainbow"),
        }
    }
}

/// Returned when a requested RGB state is unsupported.
#[derive(Debug, Eq, Error, PartialEq)]
#[error("unsupported state {0:?}; supported states: off, rainbow")]
pub struct ParseStateError(String);

impl FromStr for State {
    type Err = ParseStateError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "rainbow" => Ok(Self::Rainbow),
            _ => Err(ParseStateError(value.to_owned())),
        }
    }
}

/// A complete state request for one logical device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceState {
    device_id: DeviceId,
    state: State,
}

impl DeviceState {
    /// Creates a complete state request.
    pub const fn new(device_id: DeviceId, state: State) -> Self {
        Self { device_id, state }
    }

    /// Returns the requested logical device.
    pub const fn device_id(self) -> DeviceId {
        self.device_id
    }

    /// Returns the desired complete state.
    pub const fn state(self) -> State {
        self.state
    }
}

/// Returned when a `DEVICE:STATE` value cannot be parsed.
#[derive(Debug, Eq, Error, PartialEq)]
pub enum ParseDeviceStateError {
    /// The separator or field count is invalid.
    #[error("expected DEVICE:STATE, for example dram:off")]
    Format,
    /// The device component is unsupported.
    #[error(transparent)]
    Device(ParseDeviceIdError),
    /// The state component is unsupported.
    #[error(transparent)]
    State(ParseStateError),
}

impl FromStr for DeviceState {
    type Err = ParseDeviceStateError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some((device_id, state)) = value.split_once(':') else {
            return Err(ParseDeviceStateError::Format);
        };
        if device_id.is_empty() || state.is_empty() || state.contains(':') {
            return Err(ParseDeviceStateError::Format);
        }
        Ok(Self::new(
            device_id.parse().map_err(ParseDeviceStateError::Device)?,
            state.parse().map_err(ParseDeviceStateError::State)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceId, DeviceState, ParseDeviceStateError, State};

    #[test]
    fn parses_supported_device_and_states() {
        assert_eq!("dram".parse(), Ok(DeviceId::Dram));
        assert_eq!("off".parse(), Ok(State::Off));
        assert_eq!("rainbow".parse(), Ok(State::Rainbow));
        assert_eq!(
            "dram:off".parse(),
            Ok(DeviceState::new(DeviceId::Dram, State::Off))
        );
        assert_eq!(
            "dram:rainbow".parse(),
            Ok(DeviceState::new(DeviceId::Dram, State::Rainbow))
        );
    }

    #[test]
    fn rejects_unknown_or_malformed_instance_values() {
        assert!("gpu:off".parse::<DeviceState>().is_err());
        assert!("dram:static".parse::<DeviceState>().is_err());
        for value in ["dram", ":off", "dram:", "dram:off:extra"] {
            assert_eq!(
                value.parse::<DeviceState>(),
                Err(ParseDeviceStateError::Format)
            );
        }
    }
}
