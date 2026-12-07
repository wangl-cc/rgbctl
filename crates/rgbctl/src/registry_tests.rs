// SPDX-License-Identifier: GPL-2.0-or-later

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
