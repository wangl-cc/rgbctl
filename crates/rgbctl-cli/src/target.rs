use std::{error::Error, fmt, str::FromStr};

use rgbctl::{DeviceId, DeviceType};

/// Device types accepted in targets. Must list every [`DeviceType`].
const DEVICE_TYPES: &[DeviceType] = &[DeviceType::Dram];

/// Returns the target name of a device type. When adding one, extend [`DEVICE_TYPES`] too.
///
/// Names must not contain `-`, which separates them from the suffix in instance IDs.
pub(crate) fn device_type_name(device_type: DeviceType) -> &'static str {
    match device_type {
        DeviceType::Dram => "dram",
    }
}

fn parse_device_type(name: &str) -> Option<DeviceType> {
    DEVICE_TYPES
        .iter()
        .copied()
        .find(|device_type| device_type_name(*device_type) == name)
}

pub(crate) fn device_name(id: &DeviceId) -> String {
    format!("{}-{}", device_type_name(id.device_type), id.suffix)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DeviceSelector {
    All,
    Type(DeviceType),
    Id(DeviceId),
}

impl DeviceSelector {
    pub(crate) fn matches(&self, id: &DeviceId) -> bool {
        match self {
            Self::All => true,
            Self::Type(device_type) => *device_type == id.device_type,
            Self::Id(expected) => expected == id,
        }
    }
}

impl fmt::Display for DeviceSelector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All => formatter.write_str("all"),
            Self::Type(device_type) => formatter.write_str(device_type_name(*device_type)),
            Self::Id(id) => formatter.write_str(&device_name(id)),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ParseDeviceSelectorError {
    Empty,
    Invalid(String),
}

impl fmt::Display for ParseDeviceSelectorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("device target cannot be empty"),
            Self::Invalid(value) => write!(
                formatter,
                "unsupported device target {value:?}; expected 'all', a device type (e.g. dram), or an instance ID (e.g. dram-1)"
            ),
        }
    }
}

impl Error for ParseDeviceSelectorError {}

impl FromStr for DeviceSelector {
    type Err = ParseDeviceSelectorError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.is_empty() {
            return Err(ParseDeviceSelectorError::Empty);
        }
        if value == "all" {
            return Ok(Self::All);
        }
        if let Some(device_type) = parse_device_type(value) {
            return Ok(Self::Type(device_type));
        }
        value
            .split_once('-')
            .filter(|(_, suffix)| !suffix.is_empty() && !suffix.contains('/'))
            .and_then(|(name, suffix)| {
                Some(Self::Id(DeviceId {
                    device_type: parse_device_type(name)?,
                    suffix: suffix.to_owned(),
                }))
            })
            .ok_or_else(|| ParseDeviceSelectorError::Invalid(value.to_owned()))
    }
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
