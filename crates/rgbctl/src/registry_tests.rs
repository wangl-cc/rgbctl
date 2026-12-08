use super::{DeviceRegistry, DeviceSelector, ParseDeviceSelectorError};
use crate::device::{Device, DeviceType};
use crate::error::BoxError;
use std::cell::RefCell;
use std::rc::Rc;
use thiserror::Error;

#[derive(Debug, Error)]
#[error("unsupported test mode {0:?}")]
struct FakeModeError(String);

#[derive(Debug)]
enum FakeMode {
    Off,
    Pulse,
}

impl std::str::FromStr for FakeMode {
    type Err = FakeModeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "pulse" => Ok(Self::Pulse),
            _ => Err(FakeModeError(value.to_owned())),
        }
    }
}

#[derive(Debug, Error)]
#[error("unsupported off-only mode {0:?}")]
struct OffOnlyModeError(String);

struct OffOnlyMode;

impl std::str::FromStr for OffOnlyMode {
    type Err = OffOnlyModeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self),
            _ => Err(OffOnlyModeError(value.to_owned())),
        }
    }
}

#[derive(Debug, Error)]
#[error("injected apply failure")]
struct FakeApplyError;

struct FakeDevice {
    device_type: DeviceType,
    id_suffix: &'static str,
    location: &'static str,
    fail_apply: bool,
    applied: Rc<RefCell<Vec<String>>>,
}

impl Device for FakeDevice {
    type Mode = FakeMode;
    type ModeError = FakeModeError;

    fn device_type(&self) -> DeviceType {
        self.device_type
    }

    fn id_suffix(&self) -> String {
        self.id_suffix.to_owned()
    }

    fn name(&self) -> &str {
        "Fake Device"
    }

    fn location(&self) -> &str {
        self.location
    }

    fn supported_modes(&self) -> &'static [&'static str] {
        &["off", "pulse"]
    }

    fn apply_mode(&mut self, _mode: Self::Mode) -> Result<(), BoxError> {
        if self.fail_apply {
            return Err(Box::new(FakeApplyError));
        }
        self.applied.borrow_mut().push(self.location.to_owned());
        Ok(())
    }
}

struct OffOnlyDevice {
    id_suffix: &'static str,
    location: &'static str,
    applied: Rc<RefCell<Vec<String>>>,
}

impl Device for OffOnlyDevice {
    type Mode = OffOnlyMode;
    type ModeError = OffOnlyModeError;

    fn device_type(&self) -> DeviceType {
        DeviceType::Dram
    }

    fn id_suffix(&self) -> String {
        self.id_suffix.to_owned()
    }

    fn name(&self) -> &str {
        "Off-only Device"
    }

    fn location(&self) -> &str {
        self.location
    }

    fn supported_modes(&self) -> &'static [&'static str] {
        &["off"]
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
        "dram-1".parse(),
        Ok(DeviceSelector::Id("dram-1".to_owned()))
    );
    assert_eq!(
        "dram-0000:01:00.0".parse(),
        Ok(DeviceSelector::Id("dram-0000:01:00.0".to_owned()))
    );
    assert_eq!(
        "dram-1-4.2".parse(),
        Ok(DeviceSelector::Id("dram-1-4.2".to_owned()))
    );
}

#[test]
fn rejects_invalid_selectors() {
    assert_eq!(
        "".parse::<DeviceSelector>(),
        Err(ParseDeviceSelectorError::Empty)
    );
    assert!(matches!(
        "unknown".parse::<DeviceSelector>(),
        Err(ParseDeviceSelectorError::Invalid(_))
    ));
    assert!(matches!(
        "dram-".parse::<DeviceSelector>(),
        Err(ParseDeviceSelectorError::Invalid(_))
    ));
    assert!(matches!(
        "dram/1".parse::<DeviceSelector>(),
        Err(ParseDeviceSelectorError::Invalid(_))
    ));
}

#[test]
fn uses_hardware_suffixes_and_supports_type_and_instance_selection() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = DeviceRegistry::from_devices(vec![
        Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "1",
            location: "0x71",
            fail_apply: false,
            applied: Rc::clone(&applied),
        }),
        Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "3",
            location: "0x73",
            fail_apply: false,
            applied: Rc::clone(&applied),
        }),
    ]);

    let summaries = registry.summaries();
    assert_eq!(summaries[0].id, "dram-1");
    assert_eq!(summaries[1].id, "dram-3");

    let selected = registry
        .select(&DeviceSelector::Type(DeviceType::Dram))
        .unwrap();
    assert_eq!(selected.len(), 2);

    let one = registry
        .apply(&DeviceSelector::Id("dram-3".to_owned()), "off")
        .unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(*applied.borrow(), vec!["0x73"]);

    applied.borrow_mut().clear();
    let all_dram = registry
        .apply(&DeviceSelector::Type(DeviceType::Dram), "off")
        .unwrap();
    assert_eq!(all_dram.len(), 2);
    assert_eq!(*applied.borrow(), vec!["0x71", "0x73"]);
}

#[test]
fn select_rejects_unmatched_target() {
    let registry = DeviceRegistry::from_devices(Vec::new());
    let error = registry
        .select(&DeviceSelector::Type(DeviceType::Dram))
        .unwrap_err();
    assert!(matches!(error, crate::Error::NoMatchingDevices { .. }));
    assert!(error.to_string().contains("no discovered devices matched"));
}

#[test]
fn mixed_mode_support_rejects_before_writing_earlier_devices() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = DeviceRegistry::from_devices(vec![
        Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "1",
            location: "0x71",
            fail_apply: false,
            applied: Rc::clone(&applied),
        }),
        Box::new(OffOnlyDevice {
            id_suffix: "3",
            location: "0x73",
            applied: Rc::clone(&applied),
        }),
    ]);

    let error = registry
        .apply(&DeviceSelector::Type(DeviceType::Dram), "pulse")
        .unwrap_err();
    assert!(error.to_string().contains("unsupported lighting mode"));
    assert!(
        applied.borrow().is_empty(),
        "dram-1 must not be written when dram-3 does not support the mode"
    );
}

#[test]
fn group_apply_failure_reports_completed_device_progress_and_stops() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = DeviceRegistry::from_devices(vec![
        Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "1",
            location: "0x71",
            fail_apply: false,
            applied: Rc::clone(&applied),
        }),
        Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "2",
            location: "0x72",
            fail_apply: true,
            applied: Rc::clone(&applied),
        }),
        Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "3",
            location: "0x73",
            fail_apply: false,
            applied: Rc::clone(&applied),
        }),
    ]);

    let error = registry
        .apply(&DeviceSelector::Type(DeviceType::Dram), "off")
        .unwrap_err();
    assert!(matches!(
        error,
        crate::Error::Apply {
            ref id,
            completed_devices: 1,
            total_devices: 3,
            ..
        } if id == "dram-2"
    ));
    assert_eq!(
        error.to_string(),
        "dram-2: mode application failed (after 1/3 completed devices)"
    );
    assert_eq!(*applied.borrow(), vec!["0x71"]);
}
