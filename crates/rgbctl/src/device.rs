// SPDX-License-Identifier: GPL-2.0-or-later

//! Core device abstraction modeled after OpenRGB's `RGBController`.
//!
//! Each physical controller implements [`Device`] with its own associated
//! [`Device::Mode`] type and declares a [`DeviceType`] plus a stable,
//! hardware-derived [`Device::id_suffix`]. [`DynDevice`] provides object-safe
//! erasure via a blanket implementation so heterogeneous devices discovered at
//! runtime can live in a single registry.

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

    /// Stable, hardware-derived suffix (such as DIMM slot index `"1"` / `"3"`
    /// or PCI BDF `"0000:01:00.0"`) combined with [`DeviceType`] to form the
    /// instance ID (e.g. `"dram/1"`).
    fn id_suffix(&self) -> String;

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
    /// Hardware category of this device.
    fn device_type(&self) -> DeviceType;
    /// Stable hardware-derived instance suffix.
    fn id_suffix(&self) -> String;
    /// Human-readable device name.
    fn name(&self) -> &str;
    /// Transport location string.
    fn location(&self) -> &str;
    /// Modes supported by this device.
    fn supported_modes(&self) -> &'static [ModeInfo];
    /// Verifies device compatibility without changing lighting state.
    fn verify(&mut self) -> Result<(), BoxError>;
    /// Parses `mode` with the device's `Mode` type without touching hardware.
    fn validate_mode(&self, mode: &str) -> Result<(), BoxError>;
    /// Parses a mode string using the device's own `Mode` type and applies it.
    fn apply_mode_str(&mut self, mode: &str) -> Result<(), DynApplyError>;
}

impl<D: Device> DynDevice for D {
    fn device_type(&self) -> DeviceType {
        Device::device_type(self)
    }

    fn id_suffix(&self) -> String {
        Device::id_suffix(self)
    }

    fn name(&self) -> &str {
        Device::name(self)
    }

    fn location(&self) -> &str {
        Device::location(self)
    }

    fn supported_modes(&self) -> &'static [ModeInfo] {
        Device::supported_modes(self)
    }

    fn verify(&mut self) -> Result<(), BoxError> {
        Device::verify(self)
    }

    fn validate_mode(&self, mode: &str) -> Result<(), BoxError> {
        mode.parse::<D::Mode>()
            .map(|_| ())
            .map_err(|error| Box::new(error) as BoxError)
    }

    fn apply_mode_str(&mut self, mode: &str) -> Result<(), DynApplyError> {
        let parsed = mode
            .parse::<D::Mode>()
            .map_err(|error| DynApplyError::ParseMode(Box::new(error)))?;
        Device::apply_mode(self, parsed).map_err(DynApplyError::Apply)
    }
}
