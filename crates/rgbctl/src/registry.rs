// SPDX-License-Identifier: GPL-2.0-or-later

//! Device discovery and coordinated multi-device verification/application.

use crate::bus::smbus::SmbusBus;
use crate::device::{DeviceSelector, DeviceType, DynApplyError, DynDevice, ModeInfo};
use crate::drivers::ene;
use crate::error::{Error, ErrorKind, RetryDisposition};
use std::collections::HashMap;
use thiserror::Error;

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

/// Collection of discovered hardware devices with coordinated preflight and apply.
pub struct DeviceRegistry {
    devices: Vec<Box<dyn DynDevice>>,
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

    pub(crate) fn from_devices(mut devices: Vec<Box<dyn DynDevice>>) -> Self {
        let mut type_counts: HashMap<DeviceType, usize> = HashMap::new();
        for device in &mut devices {
            let device_type = device.device_type();
            let index = type_counts.entry(device_type).or_insert(0);
            device.set_id(format!("{device_type}/{index}"));
            *index += 1;
        }
        Self { devices }
    }

    /// Returns metadata summaries for every discovered device in deterministic order.
    pub fn summaries(&self) -> Vec<DeviceSummary> {
        self.devices
            .iter()
            .map(|device| DeviceSummary {
                id: device.id().to_owned(),
                device_type: device.device_type(),
                name: device.name().to_owned(),
                location: device.location().to_owned(),
                supported_modes: device.supported_modes(),
            })
            .collect()
    }

    fn matching_indices(&self, selector: &DeviceSelector) -> Result<Vec<usize>, Error> {
        let indices: Vec<usize> = self
            .devices
            .iter()
            .enumerate()
            .filter(|(_, device)| selector.matches(device.as_ref()))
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
            let device = &mut self.devices[index];
            device.verify().map_err(|source| {
                Error::from_boxed(
                    device.id(),
                    ErrorKind::Verification,
                    RetryDisposition::Never,
                    source,
                )
            })?;
            verified.push(DeviceSummary {
                id: device.id().to_owned(),
                device_type: device.device_type(),
                name: device.name().to_owned(),
                location: device.location().to_owned(),
                supported_modes: device.supported_modes(),
            });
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
            let device = &mut self.devices[index];
            device.verify().map_err(|source| {
                Error::from_boxed(
                    device.id(),
                    ErrorKind::Verification,
                    RetryDisposition::Never,
                    source,
                )
            })?;
        }

        let mut applied = Vec::with_capacity(indices.len());
        for index in indices {
            let device = &mut self.devices[index];
            device.apply_mode_str(mode).map_err(|err| match err {
                DynApplyError::ParseMode(source) => Error::from_boxed(
                    device.id(),
                    ErrorKind::UnsupportedMode,
                    RetryDisposition::Never,
                    source,
                ),
                DynApplyError::Apply(source) => Error::from_boxed(
                    device.id(),
                    ErrorKind::Apply,
                    RetryDisposition::Never,
                    source,
                ),
            })?;
            applied.push(DeviceSummary {
                id: device.id().to_owned(),
                device_type: device.device_type(),
                name: device.name().to_owned(),
                location: device.location().to_owned(),
                supported_modes: device.supported_modes(),
            });
        }

        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceRegistry;
    use crate::device::{Device, DeviceSelector, DeviceType, ModeInfo, RegisteredDevice};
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
    fn assigns_per_type_ids_and_supports_type_and_instance_selection() {
        let applied = Rc::new(RefCell::new(Vec::new()));
        let mut registry = DeviceRegistry::from_devices(vec![
            Box::new(RegisteredDevice::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-0",
                fail_verify: false,
                applied: Rc::clone(&applied),
            })),
            Box::new(RegisteredDevice::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-1",
                fail_verify: false,
                applied: Rc::clone(&applied),
            })),
            Box::new(RegisteredDevice::new(FakeDevice {
                device_type: DeviceType::Gpu,
                location: "pci-0",
                fail_verify: false,
                applied: Rc::clone(&applied),
            })),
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
            Box::new(RegisteredDevice::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-0",
                fail_verify: false,
                applied: Rc::clone(&applied),
            })),
            Box::new(RegisteredDevice::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-1",
                fail_verify: true,
                applied: Rc::clone(&applied),
            })),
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
        let mut registry =
            DeviceRegistry::from_devices(vec![Box::new(RegisteredDevice::new(FakeDevice {
                device_type: DeviceType::Dram,
                location: "slot-0",
                fail_verify: false,
                applied,
            }))]);

        let error = registry
            .apply(&DeviceSelector::Type(DeviceType::Dram), "rainbow")
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedMode);
    }
}
