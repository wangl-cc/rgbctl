// SPDX-License-Identifier: GPL-2.0-or-later

//! Core device abstraction modeled after OpenRGB's `RGBController`.
//!
//! Each physical controller implements [`Device`] with its own associated
//! [`Device::Mode`] type and declares a [`DeviceType`] (rather than a hardcoded
//! global device enum). [`DynDevice`] provides object-safe erasure so
//! heterogeneous devices discovered at runtime can live in a single list.

use crate::error::BoxError;
use std::error::Error as StdError;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Hardware category of an RGB device (modeled after OpenRGB's `device_type`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum DeviceType {
    /// RGB DRAM module controller.
    Dram,
    /// Motherboard / chipset RGB controller.
    Motherboard,
    /// Graphics card RGB controller.
    Gpu,
    /// External or internal LED strip / hub controller.
    LedStrip,
}

impl DeviceType {
    /// Returns the canonical lowercase CLI prefix for this device type.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dram => "dram",
            Self::Motherboard => "motherboard",
            Self::Gpu => "gpu",
            Self::LedStrip => "led-strip",
        }
    }
}

impl fmt::Display for DeviceType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Returned when a device type name is not recognized.
#[derive(Debug, Eq, Error, PartialEq)]
#[error("unknown device type {0:?}")]
pub struct ParseDeviceTypeError(String);

impl FromStr for DeviceType {
    type Err = ParseDeviceTypeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "dram" => Ok(Self::Dram),
            "motherboard" => Ok(Self::Motherboard),
            "gpu" => Ok(Self::Gpu),
            "led-strip" => Ok(Self::LedStrip),
            _ => Err(ParseDeviceTypeError(value.to_owned())),
        }
    }
}

/// Metadata describing one lighting mode supported by a device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModeInfo {
    /// Canonical mode name accepted by the device's `Mode::from_str`.
    pub name: &'static str,
    /// Short human-readable description shown by `rgbctl list`.
    pub description: &'static str,
}

/// Strongly typed hardware device with a device-specific `Mode` type.
pub trait Device {
    /// Mode type accepted and interpreted by this device.
    type Mode: FromStr<Err = Self::ModeError>;
    /// Error returned when parsing a mode string for this device.
    type ModeError: StdError + Send + Sync + 'static;

    /// Hardware category of this device.
    fn device_type(&self) -> DeviceType;

    /// Human-readable device name (e.g. `"ENE DRAM SMBus Controller"`).
    fn name(&self) -> &str;

    /// Transport location string (e.g. `"/dev/i2c-1 @ 0x71"`).
    fn location(&self) -> &str;

    /// Modes supported by this device.
    fn supported_modes(&self) -> &'static [ModeInfo];

    /// Verifies device identity and firmware compatibility without changing lighting state.
    fn verify(&mut self) -> Result<(), BoxError>;

    /// Applies a strongly typed device mode.
    fn apply_mode(&mut self, mode: Self::Mode) -> Result<(), BoxError>;
}

/// Error returned by [`DynDevice::apply_mode_str`] distinguishing mode-parsing
/// failures from hardware application failures.
#[derive(Debug)]
pub enum DynApplyError {
    /// The mode string was rejected by the device's `Mode` parser before any hardware write.
    ParseMode(BoxError),
    /// Applying the parsed mode to hardware failed.
    Apply(BoxError),
}

/// Object-safe device handle allowing heterogeneous devices in a single registry.
///
/// Automatically implemented for every [`Device`].
pub trait DynDevice {
    /// Stable instance identifier assigned by the registry (e.g. `"dram/0"`).
    fn id(&self) -> &str;
    /// Sets the stable instance identifier assigned by the registry.
    fn set_id(&mut self, id: String);
    /// Hardware category of this device.
    fn device_type(&self) -> DeviceType;
    /// Human-readable device name.
    fn name(&self) -> &str;
    /// Transport location string.
    fn location(&self) -> &str;
    /// Modes supported by this device.
    fn supported_modes(&self) -> &'static [ModeInfo];
    /// Verifies device compatibility without changing lighting state.
    fn verify(&mut self) -> Result<(), BoxError>;
    /// Parses a mode string using the device's own `Mode` type and applies it.
    fn apply_mode_str(&mut self, mode: &str) -> Result<(), DynApplyError>;
}

/// Blanket adapter wrapper giving any [`Device`] a registry-assigned `id`.
pub(crate) struct RegisteredDevice<D> {
    id: String,
    inner: D,
}

impl<D: Device> RegisteredDevice<D> {
    pub(crate) fn new(inner: D) -> Self {
        Self {
            id: String::new(),
            inner,
        }
    }
}

impl<D: Device> DynDevice for RegisteredDevice<D> {
    fn id(&self) -> &str {
        &self.id
    }

    fn set_id(&mut self, id: String) {
        self.id = id;
    }

    fn device_type(&self) -> DeviceType {
        self.inner.device_type()
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn location(&self) -> &str {
        self.inner.location()
    }

    fn supported_modes(&self) -> &'static [ModeInfo] {
        self.inner.supported_modes()
    }

    fn verify(&mut self) -> Result<(), BoxError> {
        self.inner.verify()
    }

    fn apply_mode_str(&mut self, mode: &str) -> Result<(), DynApplyError> {
        let parsed = mode
            .parse::<D::Mode>()
            .map_err(|error| DynApplyError::ParseMode(Box::new(error)))?;
        self.inner.apply_mode(parsed).map_err(DynApplyError::Apply)
    }
}

/// Target selector matching either all devices of a [`DeviceType`] (e.g. `"dram"`),
/// a single instance ID (e.g. `"dram/0"`), or `"all"`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceSelector {
    /// Select every discovered device.
    All,
    /// Select every discovered device of a given [`DeviceType`].
    Type(DeviceType),
    /// Select one specific discovered device by instance ID (e.g. `"dram/0"`).
    Id(String),
}

impl DeviceSelector {
    /// Returns `true` if `device` matches this selector.
    pub fn matches(&self, device: &dyn DynDevice) -> bool {
        match self {
            Self::All => true,
            Self::Type(device_type) => device.device_type() == *device_type,
            Self::Id(id) => device.id() == id,
        }
    }
}

impl fmt::Display for DeviceSelector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All => formatter.write_str("all"),
            Self::Type(device_type) => device_type.fmt(formatter),
            Self::Id(id) => formatter.write_str(id),
        }
    }
}

/// Returned when a device selector string is empty or malformed.
#[derive(Debug, Eq, Error, PartialEq)]
pub enum ParseDeviceSelectorError {
    /// The selector was empty.
    #[error("device target cannot be empty")]
    Empty,
    /// The selector contains `:` which conflicts with `TARGET:MODE` syntax.
    #[error("device target {0:?} must not contain ':' (use '/' for instance IDs, e.g. dram/0)")]
    ContainsColon(String),
    /// The selector did not match a known device type or `TYPE/INDEX` instance ID.
    #[error(
        "unsupported device target {0:?}; expected 'all', a device type (e.g. dram), or an instance ID (e.g. dram/0)"
    )]
    Invalid(String),
}

impl FromStr for DeviceSelector {
    type Err = ParseDeviceSelectorError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.is_empty() {
            return Err(ParseDeviceSelectorError::Empty);
        }
        if value.contains(':') {
            return Err(ParseDeviceSelectorError::ContainsColon(value.to_owned()));
        }
        if value == "all" {
            return Ok(Self::All);
        }
        if let Ok(device_type) = value.parse::<DeviceType>() {
            return Ok(Self::Type(device_type));
        }
        if let Some((prefix, index)) = value.split_once('/') {
            if prefix.parse::<DeviceType>().is_ok()
                && !index.is_empty()
                && index.chars().all(|ch| ch.is_ascii_digit())
            {
                return Ok(Self::Id(value.to_owned()));
            }
        }
        Err(ParseDeviceSelectorError::Invalid(value.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceSelector, DeviceType, ParseDeviceSelectorError};

    #[test]
    fn parses_type_instance_and_all_selectors() {
        assert_eq!("all".parse(), Ok(DeviceSelector::All));
        assert_eq!("dram".parse(), Ok(DeviceSelector::Type(DeviceType::Dram)));
        assert_eq!(
            "dram/0".parse(),
            Ok(DeviceSelector::Id("dram/0".to_owned()))
        );
        assert_eq!("gpu/1".parse(), Ok(DeviceSelector::Id("gpu/1".to_owned())));
    }

    #[test]
    fn rejects_invalid_or_colon_selectors() {
        assert_eq!(
            "".parse::<DeviceSelector>(),
            Err(ParseDeviceSelectorError::Empty)
        );
        assert!(matches!(
            "dram:0".parse::<DeviceSelector>(),
            Err(ParseDeviceSelectorError::ContainsColon(_))
        ));
        assert!(matches!(
            "unknown".parse::<DeviceSelector>(),
            Err(ParseDeviceSelectorError::Invalid(_))
        ));
        assert!(matches!(
            "dram/".parse::<DeviceSelector>(),
            Err(ParseDeviceSelectorError::Invalid(_))
        ));
        assert!(matches!(
            "dram/abc".parse::<DeviceSelector>(),
            Err(ParseDeviceSelectorError::Invalid(_))
        ));
    }
}
