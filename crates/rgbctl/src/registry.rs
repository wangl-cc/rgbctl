//! Device discovery, target selection, and coordinated mode application.

use crate::bus::smbus::SmbusBus;
use crate::device::{DeviceType, DynDevice};
use crate::drivers::ene;
use crate::error::{Error, RetryDisposition};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Target selector matching either all devices of a [`DeviceType`] (e.g. `"dram"`),
/// a single instance ID (e.g. `"dram/1"` or `"gpu/0000:01:00.0"`), or `"all"`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceSelector {
    /// Select every discovered device.
    All,
    /// Select every discovered device of a given [`DeviceType`].
    Type(DeviceType),
    /// Select one specific discovered device by instance ID (e.g. `"dram/1"`).
    Id(String),
}

impl DeviceSelector {
    fn matches(&self, id: &str, device_type: DeviceType) -> bool {
        match self {
            Self::All => true,
            Self::Type(expected_type) => device_type == *expected_type,
            Self::Id(expected_id) => id == expected_id,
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
    /// The selector did not match a known device type or `TYPE/SUFFIX` instance ID.
    #[error(
        "unsupported device target {0:?}; expected 'all', a device type (e.g. dram), or an instance ID (e.g. dram/1)"
    )]
    Invalid(String),
}

impl FromStr for DeviceSelector {
    type Err = ParseDeviceSelectorError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.is_empty() {
            return Err(ParseDeviceSelectorError::Empty);
        }
        if value == "all" {
            return Ok(Self::All);
        }
        if let Ok(device_type) = value.parse::<DeviceType>() {
            return Ok(Self::Type(device_type));
        }
        if let Some((prefix, suffix)) = value.split_once('/') {
            if prefix.parse::<DeviceType>().is_ok() && !suffix.is_empty() && !suffix.contains('/') {
                return Ok(Self::Id(value.to_owned()));
            }
        }
        Err(ParseDeviceSelectorError::Invalid(value.to_owned()))
    }
}

/// Immutable metadata snapshot for one discovered and verified RGB device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceSummary {
    /// Registry-assigned instance ID derived from device type and hardware slot (e.g. `"dram/1"`).
    pub id: String,
    /// Hardware category of the device.
    pub device_type: DeviceType,
    /// Human-readable device name.
    pub name: String,
    /// Transport location string.
    pub location: String,
    /// Canonical mode names supported by this device.
    pub supported_modes: &'static [&'static str],
}

#[derive(Debug, Error)]
#[error("no discovered devices matched target {selector:?}")]
struct NoMatchingDevicesError {
    selector: String,
}

struct DeviceEntry {
    id: String,
    device: Box<dyn DynDevice>,
}

impl DeviceEntry {
    fn summary(&self) -> DeviceSummary {
        DeviceSummary {
            id: self.id.clone(),
            device_type: self.device.device_type(),
            name: self.device.name().to_owned(),
            location: self.device.location().to_owned(),
            supported_modes: self.device.supported_modes(),
        }
    }
}

/// Collection of discovered, verified hardware devices with coordinated mode application.
pub struct DeviceRegistry {
    entries: Vec<DeviceEntry>,
}

impl DeviceRegistry {
    /// Discovers and verifies all supported RGB devices across safe system buses.
    pub fn discover() -> Result<Self, Error> {
        let buses = SmbusBus::discover_dimm_buses().map_err(|source| {
            Error::new(
                "smbus: bus discovery failed",
                source.retry_disposition(),
                source,
            )
        })?;

        let mut devices = Vec::new();
        for bus in &buses {
            let mut found = ene::detect_on_bus(bus).map_err(|source| {
                Error::new(
                    format!("{}: bus access failed", bus.path().display()),
                    source.retry_disposition(),
                    source,
                )
            })?;
            devices.append(&mut found);
        }

        Ok(Self::from_devices(devices))
    }

    pub(crate) fn from_devices(devices: Vec<Box<dyn DynDevice>>) -> Self {
        let entries = devices
            .into_iter()
            .map(|device| DeviceEntry {
                id: format!("{}/{}", device.device_type(), device.id_suffix()),
                device,
            })
            .collect();
        Self { entries }
    }

    /// Returns metadata summaries for every discovered device in deterministic order.
    pub fn summaries(&self) -> Vec<DeviceSummary> {
        self.entries.iter().map(DeviceEntry::summary).collect()
    }

    fn matching_indices(&self, selector: &DeviceSelector) -> Result<Vec<usize>, Error> {
        let indices: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| selector.matches(&entry.id, entry.device.device_type()))
            .map(|(index, _)| index)
            .collect();

        if indices.is_empty() {
            return Err(Error::new(
                format!("{selector}: no matching RGB devices found"),
                RetryDisposition::Never,
                NoMatchingDevicesError {
                    selector: selector.to_string(),
                },
            ));
        }

        Ok(indices)
    }

    /// Returns summaries for all discovered devices matching `selector`.
    pub fn select(&self, selector: &DeviceSelector) -> Result<Vec<DeviceSummary>, Error> {
        let indices = self.matching_indices(selector)?;
        Ok(indices
            .into_iter()
            .map(|index| self.entries[index].summary())
            .collect())
    }

    /// Validates mode support across all matching devices before applying `mode`
    /// to each one.
    pub fn apply(
        &mut self,
        selector: &DeviceSelector,
        mode: &str,
    ) -> Result<Vec<DeviceSummary>, Error> {
        let indices = self.matching_indices(selector)?;

        // Ensure every matched target accepts the mode before writing any device.
        for &index in &indices {
            let entry = &self.entries[index];
            entry.device.validate_mode(mode).map_err(|source| {
                Error::from_boxed(
                    format!("{}: unsupported lighting mode", entry.id),
                    RetryDisposition::Never,
                    source,
                )
            })?;
        }

        let mut applied = Vec::with_capacity(indices.len());
        for index in indices {
            let entry = &mut self.entries[index];
            entry.device.apply_mode_str(mode).map_err(|source| {
                Error::from_boxed(
                    format!("{}: mode application failed", entry.id),
                    RetryDisposition::Never,
                    source,
                )
            })?;
            applied.push(entry.summary());
        }

        Ok(applied)
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
