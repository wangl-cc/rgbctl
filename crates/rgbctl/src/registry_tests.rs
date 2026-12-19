use std::{cell::RefCell, error::Error as StdError, io, rc::Rc, sync::Arc};

use thiserror::Error;

use super::DeviceRegistry;
use crate::{
    device::{Device, DeviceId, DeviceType, UnavailableDevice, UnavailableReason},
    error::BoxError,
};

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
fn applies_only_matching_devices_in_discovery_order() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = DeviceRegistry {
        devices: vec![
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
        ],
        unavailable: Vec::new(),
    };

    let summaries = registry.summaries();
    assert_eq!(summaries[0].id.suffix, "1");
    assert_eq!(summaries[1].id.suffix, "3");

    let completed = registry.apply(|id| id.suffix == "3", "off").unwrap();
    assert_eq!(completed, vec![summaries[1].clone()]);
    assert_eq!(*applied.borrow(), vec!["0x73"]);

    applied.borrow_mut().clear();
    assert_eq!(registry.apply(|_| true, "off").unwrap(), summaries);
    assert_eq!(*applied.borrow(), vec!["0x71", "0x73"]);

    applied.borrow_mut().clear();
    assert!(registry.apply(|_| false, "off").unwrap().is_empty());
    assert!(applied.borrow().is_empty());
}

fn unavailable(suffix: &str, reason: UnavailableReason) -> UnavailableDevice {
    UnavailableDevice {
        id: DeviceId {
            device_type: DeviceType::Dram,
            suffix: suffix.to_owned(),
        },
        location: format!("0x7{suffix}"),
        reason,
        source: Arc::new(io::Error::other("injected probe failure")),
    }
}

fn registry_with_unavailable(
    reason: UnavailableReason,
    applied: &Rc<RefCell<Vec<String>>>,
) -> DeviceRegistry {
    DeviceRegistry {
        devices: vec![Box::new(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "1",
            location: "0x71",
            fail_apply: false,
            applied: Rc::clone(applied),
        })],
        unavailable: vec![unavailable("3", reason)],
    }
}

fn assert_unavailable(error: &crate::Error) {
    assert!(matches!(error, crate::Error::Unavailable { id, .. } if id.suffix == "3"));
    assert_eq!(
        error.source().unwrap().to_string(),
        "injected probe failure"
    );
    assert_eq!(error.retry_disposition(), crate::RetryDisposition::Never);
}

#[test]
fn detected_candidates_keep_unavailable_devices() {
    let mut registry = DeviceRegistry {
        devices: Vec::new(),
        unavailable: Vec::new(),
    };
    registry.add_candidates(vec![
        Err(unavailable("0", UnavailableReason::Incompatible)),
        Ok(FakeDevice {
            device_type: DeviceType::Dram,
            id_suffix: "1",
            location: "0x71",
            fail_apply: false,
            applied: Rc::default(),
        }),
        Err(unavailable("3", UnavailableReason::Unverified)),
    ]);

    let verified: Vec<_> = registry
        .summaries()
        .into_iter()
        .map(|d| d.id.suffix)
        .collect();
    assert_eq!(verified, ["1"]);
    let unavailable: Vec<_> = registry
        .unavailable()
        .iter()
        .map(|device| (device.id.suffix.as_str(), device.reason))
        .collect();
    assert_eq!(unavailable, [
        ("0", UnavailableReason::Incompatible),
        ("3", UnavailableReason::Unverified),
    ]);
}

#[test]
fn unverified_device_is_reported_before_an_incompatible_one() {
    let mut registry = DeviceRegistry {
        devices: Vec::new(),
        unavailable: vec![
            unavailable("2", UnavailableReason::Incompatible),
            unavailable("3", UnavailableReason::Unverified),
        ],
    };
    assert_unavailable(&registry.apply(|_| true, "off").unwrap_err());
}

#[test]
fn unverified_match_rejects_the_batch_before_any_write() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = registry_with_unavailable(UnavailableReason::Unverified, &applied);

    assert_unavailable(&registry.apply(|_| true, "off").unwrap_err());
    assert!(applied.borrow().is_empty());

    // An unverified device outside the selection does not block other devices.
    assert_eq!(
        registry.apply(|id| id.suffix == "1", "off").unwrap().len(),
        1
    );
    assert_eq!(*applied.borrow(), vec!["0x71"]);
}

#[test]
fn incompatible_match_fails_only_when_no_other_device_matches() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = registry_with_unavailable(UnavailableReason::Incompatible, &applied);

    assert_unavailable(&registry.apply(|id| id.suffix == "3", "off").unwrap_err());
    assert!(applied.borrow().is_empty());

    assert_eq!(registry.apply(|_| true, "off").unwrap().len(), 1);
    assert_eq!(*applied.borrow(), vec!["0x71"]);
}

#[test]
fn mixed_mode_support_rejects_before_writing_earlier_devices() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = DeviceRegistry {
        devices: vec![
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
        ],
        unavailable: Vec::new(),
    };

    let error = registry.apply(|_| true, "pulse").unwrap_err();
    assert!(error.to_string().contains("unsupported lighting mode"));
    assert!(
        applied.borrow().is_empty(),
        "dram-1 must not be written when dram-3 does not support the mode"
    );
}

#[test]
fn group_apply_failure_reports_completed_device_progress_and_stops() {
    let applied = Rc::new(RefCell::new(Vec::new()));
    let mut registry = DeviceRegistry {
        devices: vec![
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
        ],
        unavailable: Vec::new(),
    };

    let error = registry.apply(|_| true, "off").unwrap_err();
    assert!(matches!(
        error,
        crate::Error::Apply {
            ref id,
            completed_devices: 1,
            total_devices: 3,
            ..
        } if id == &(DeviceId { device_type: DeviceType::Dram, suffix: "2".to_owned() })
    ));
    assert_eq!(
        error.to_string(),
        "mode application failed (after 1/3 completed devices)"
    );
    assert_eq!(*applied.borrow(), vec!["0x71"]);
}
