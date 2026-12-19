//! Core device abstraction modeled after OpenRGB's `RGBController`.
//!
//! Hardware detectors verify device identity and compatibility before
//! constructing a [`Device`] instance. Each physical controller implements
//! [`Device`] with its own associated [`Device::Mode`] type, declares a
//! [`DeviceType`], and provides a stable hardware-derived [`Device::id_suffix`].

use std::{error::Error as StdError, str::FromStr, sync::Arc};

use crate::error::BoxError;

/// Hardware category of an RGB device (modeled after OpenRGB's `device_type`).
///
/// Deliberately exhaustive: a frontend that names categories must fail to
/// compile when one is added, rather than present the new hardware as unknown.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeviceType {
    /// RGB DRAM module controller.
    Dram,
}

/// Hardware category and hardware-derived identifier for a device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceId {
    /// Hardware category of the device.
    pub device_type: DeviceType,
    /// Driver-supplied identifier within the device's hardware scope.
    pub suffix: String,
}

/// Detected or suspected device that cannot be controlled.
#[derive(Clone, Debug)]
pub struct UnavailableDevice {
    /// Hardware identity of the device.
    pub id: DeviceId,
    /// Transport location string.
    pub location: String,
    /// Why the device cannot be controlled.
    pub reason: UnavailableReason,
    /// Driver-specific cause.
    pub source: Arc<dyn StdError + Send + Sync + 'static>,
}

/// Why a detected or suspected device cannot be controlled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnavailableReason {
    /// The device was identified and is known to be unsupported.
    Incompatible,
    /// A transfer failed before the device could be identified, so it may be a
    /// supported device.
    Unverified,
}

/// Strongly typed hardware device with a device-specific `Mode` type.
pub trait Device {
    /// Mode type accepted and interpreted by this device.
    type Mode: FromStr<Err = Self::ModeError>;
    /// Error returned when parsing a mode string for this device.
    type ModeError: StdError + Send + Sync + 'static;

    /// Hardware category of this device.
    fn device_type(&self) -> DeviceType;

    /// Stable, hardware-derived suffix, such as a DIMM slot offset or PCI address.
    fn id_suffix(&self) -> String;

    /// Human-readable device name (e.g. `"ENE DRAM SMBus Controller"`).
    fn name(&self) -> &str;

    /// Transport location string (e.g. `"/dev/i2c-1 @ 0x71"`).
    fn location(&self) -> &str;

    /// Canonical mode names supported by this device.
    fn supported_modes(&self) -> &'static [&'static str];

    /// Applies a strongly typed device mode to this verified device.
    fn apply_mode(&mut self, mode: Self::Mode) -> Result<(), BoxError>;
}

/// Object-safe device handle allowing heterogeneous devices in a single registry.
///
/// Automatically implemented for every [`Device`].
pub trait DynDevice {
    /// Hardware identity of this device.
    fn id(&self) -> DeviceId {
        DeviceId {
            device_type: self.device_type(),
            suffix: self.id_suffix(),
        }
    }

    /// Hardware category of this device.
    fn device_type(&self) -> DeviceType;
    /// Stable hardware-derived instance suffix.
    fn id_suffix(&self) -> String;
    /// Human-readable device name.
    fn name(&self) -> &str;
    /// Transport location string.
    fn location(&self) -> &str;
    /// Canonical mode names supported by this device.
    fn supported_modes(&self) -> &'static [&'static str];
    /// Parses `mode` with the device's `Mode` type without touching hardware.
    fn validate_mode(&self, mode: &str) -> Result<(), BoxError>;
    /// Parses a mode string using the device's own `Mode` type and applies it.
    fn apply_mode_str(&mut self, mode: &str) -> Result<(), BoxError>;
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

    fn supported_modes(&self) -> &'static [&'static str] {
        Device::supported_modes(self)
    }

    fn validate_mode(&self, mode: &str) -> Result<(), BoxError> {
        mode.parse::<D::Mode>()
            .map(|_| ())
            .map_err(|error| Box::new(error) as BoxError)
    }

    fn apply_mode_str(&mut self, mode: &str) -> Result<(), BoxError> {
        let parsed = mode
            .parse::<D::Mode>()
            .map_err(|error| Box::new(error) as BoxError)?;
        Device::apply_mode(self, parsed)
    }
}
