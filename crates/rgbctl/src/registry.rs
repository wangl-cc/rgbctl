// SPDX-License-Identifier: GPL-2.0-or-later

//! Device discovery, target selection, and coordinated preflight/apply.

use crate::bus::smbus::SmbusBus;
use crate::device::{DeviceType, DynApplyError, DynDevice, ModeInfo};
use crate::drivers::ene;
use crate::error::{Error, ErrorKind, RetryDisposition};
use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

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

/// Immutable metadata snapshot for one discovered RGB device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceSummary {
    /// Registry-assigned instance ID (e.g. `"dram/0"`).
    pub id: String,
    /// Hardware category of the device.
    pub device_type: DeviceType,
    /// Human-readable device name.
    pub name: String,
    /// Transport location string.
    pub location: String,
    /// Modes supported by this device.
    pub supported_modes: &'static [ModeInfo],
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

/// Collection of discovered hardware devices with coordinated preflight and apply.
pub struct DeviceRegistry {
    entries: Vec<DeviceEntry>,
}

impl DeviceRegistry {
    /// Discovers all supported RGB devices across safe system buses.
    pub fn discover() -> Result<Self, Error> {
        let buses = SmbusBus::discover_dimm_buses().map_err(|source| {
            Error::new("smbus", ErrorKind::Bus, source.retry_disposition(), source)
        })?;

        let mut devices = Vec::new();
        for bus in &buses {
            let mut found = ene::detect_on_bus(bus).map_err(|source| {
                Error::new(
                    bus.path().display().to_string(),
                    ErrorKind::Bus,
                    source.retry_disposition(),
                    source,
                )
            })?;
            devices.append(&mut found);
        }

        Ok(Self::from_devices(devices))
    }

    pub(crate) fn from_devices(devices: Vec<Box<dyn DynDevice>>) -> Self {
        let mut type_counts: HashMap<DeviceType, usize> = HashMap::new();
        let entries = devices
            .into_iter()
            .map(|device| {
                let device_type = device.device_type();
                let index = type_counts.entry(device_type).or_insert(0);
                let id = format!("{device_type}/{index}");
                *index += 1;
                DeviceEntry { id, device }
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
                selector.to_string(),
                ErrorKind::NoMatchingDevices,
                RetryDisposition::Never,
                NoMatchingDevicesError {
                    selector: selector.to_string(),
                },
            ));
        }

        Ok(indices)
    }

    /// Verifies all devices matching `selector` without changing lighting state.
    pub fn verify(&mut self, selector: &DeviceSelector) -> Result<Vec<DeviceSummary>, Error> {
        let indices = self.matching_indices(selector)?;
        let mut verified = Vec::with_capacity(indices.len());

        for index in indices {
            let entry = &mut self.entries[index];
            entry.device.verify().map_err(|source| {
                Error::from_boxed(
                    entry.id.as_str(),
                    ErrorKind::Verification,
                    RetryDisposition::Never,
                    source,
                )
            })?;
            verified.push(entry.summary());
        }

        Ok(verified)
    }

    /// Verifies all matching devices (preflight), then applies `mode` to each one.
    pub fn apply(
        &mut self,
        selector: &DeviceSelector,
        mode: &str,
    ) -> Result<Vec<DeviceSummary>, Error> {
        let indices = self.matching_indices(selector)?;

        // Preflight verification across every selected target before any write.
        for &index in &indices {
            let entry = &mut self.entries[index];
            entry.device.verify().map_err(|source| {
                Error::from_boxed(
                    entry.id.as_str(),
                    ErrorKind::Verification,
                    RetryDisposition::Never,
                    source,
                )
            })?;
        }

        let mut applied = Vec::with_capacity(indices.len());
        for index in indices {
            let entry = &mut self.entries[index];
            entry.device.apply_mode_str(mode).map_err(|err| match err {
                DynApplyError::ParseMode(source) => Error::from_boxed(
                    entry.id.as_str(),
                    ErrorKind::UnsupportedMode,
                    RetryDisposition::Never,
                    source,
                ),
                DynApplyError::Apply(source) => Error::from_boxed(
                    entry.id.as_str(),
                    ErrorKind::Apply,
                    RetryDisposition::Never,
                    source,
                ),
            })?;
            applied.push(entry.summary());
        }

        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceRegistry, DeviceSelector, ParseDeviceSelectorError};
    use crate::device::{Device, DeviceType, ModeInfo};
    use crate::error::{BoxError, ErrorKind};
    use std::cell::RefCell;
    use std::rc::Rc;
    use thiserror::Error;

    #[derive(Debug, Error)]
    #[error("unsupported test mode {0:?}")]
    struct FakeModeError(String);

    #[derive(Debug)]
    enum FakeMode {
        Off,
    }

    impl std::str::FromStr for FakeMode {
        type Err = FakeModeError;

        fn from_str(value: &str) -> Result<Self, Self::Err> {
            match value {
                "off" => Ok(Self::Off),
                _ => Err(FakeModeError(value.to_owned())),
            }
        }
    }

    #[derive(Debug, Error)]
    #[error("injected verify error")]
    struct FakeVerifyError;

    struct FakeDevice {
        device_type: DeviceType,
        location: &'static str,
        fail_verify: bool,
        applied: Rc<RefCell<Vec<String>>>,
    }

    impl Device for FakeDevice {
        type Mode = FakeMode;
        type ModeError = FakeModeError;

        fn device_type(&self) -> DeviceType {
            self.device_type
        }

        fn name(&self) -> &str {
            "Fake Device"
        }

        fn location(&self) -> &str {
            self.location
        }

        fn supported_modes(&self) -> &'static [ModeInfo] {
            &[ModeInfo {
                name: "off",
                description: "Off",
            }]
        }

        fn verify(&mut self) -> Result<(), BoxError> {
            if self.fail_verify {
                Err(Box::new(FakeVerifyError))
            } else {
                Ok(())
            }
        }

        fn apply_mode(&mut self, _mode: Self::Mode) -> Result<(), BoxError> {
            self.applied.borrow_mut().push(self.location.to_owned());
            Ok(())
        }
    }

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

    #[test]
    fn assigns_per_type_ids_and_supports_type_and_instance_selection() {
        let applied = Rc::new(RefCell::new(Vec::new()));
        let mut registry = DeviceRegistry::from_devices(vec![
            Box::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-0",
                fail_verify: false,
                applied: Rc::clone(&applied),
            }),
            Box::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-1",
                fail_verify: false,
                applied: Rc::clone(&applied),
            }),
            Box::new(FakeDevice {
                device_type: DeviceType::Gpu,
                location: "pci-0",
                fail_verify: false,
                applied: Rc::clone(&applied),
            }),
        ]);

        let summaries = registry.summaries();
        assert_eq!(summaries[0].id, "dram/0");
        assert_eq!(summaries[1].id, "dram/1");
        assert_eq!(summaries[2].id, "gpu/0");

        let one = registry
            .apply(&DeviceSelector::Id("dram/1".to_owned()), "off")
            .unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(*applied.borrow(), vec!["slot-1"]);

        applied.borrow_mut().clear();
        let all_dram = registry
            .apply(&DeviceSelector::Type(DeviceType::Dram), "off")
            .unwrap();
        assert_eq!(all_dram.len(), 2);
        assert_eq!(*applied.borrow(), vec!["slot-0", "slot-1"]);
    }

    #[test]
    fn preflight_failure_on_second_device_prevents_all_writes() {
        let applied = Rc::new(RefCell::new(Vec::new()));
        let mut registry = DeviceRegistry::from_devices(vec![
            Box::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-0",
                fail_verify: false,
                applied: Rc::clone(&applied),
            }),
            Box::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-1",
                fail_verify: true,
                applied: Rc::clone(&applied),
            }),
        ]);

        let error = registry
            .apply(&DeviceSelector::Type(DeviceType::Dram), "off")
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Verification);
        assert_eq!(error.target(), "dram/1");
        assert!(applied.borrow().is_empty());
    }

    #[test]
    fn rejects_unsupported_mode_via_device_mode_parser() {
        let applied = Rc::new(RefCell::new(Vec::new()));
        let mut registry = DeviceRegistry::from_devices(vec![Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            location: "slot-0",
            fail_verify: false,
            applied,
        })]);

        let error = registry
            .apply(&DeviceSelector::Type(DeviceType::Dram), "rainbow")
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedMode);
    }
}
