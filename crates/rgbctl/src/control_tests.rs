use std::{cell::RefCell, error::Error as StdError, io, rc::Rc, sync::Arc};

use thiserror::Error;

use super::{DeviceHandle, apply, into_handles};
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

fn fake_device(
    id_suffix: &'static str,
    location: &'static str,
    applied: &Rc<RefCell<Vec<String>>>,
) -> FakeDevice {
    FakeDevice {
        device_type: DeviceType::Dram,
        id_suffix,
        location,
        fail_apply: false,
        applied: Rc::clone(applied),
    }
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

fn assert_unavailable(error: &crate::Error) {
    assert!(matches!(error, crate::Error::Unavailable { id, .. } if id.suffix == "3"));
    assert_eq!(
        error.source().unwrap().to_string(),
        "injected probe failure"
    );
    assert_eq!(error.retry_disposition(), crate::RetryDisposition::Never);
}

#[test]
fn converting_driver_results_preserves_failures_and_probe_order() {
    let applied = Rc::default();
    let mut devices: Vec<_> = into_handles(vec![
        Err(unavailable("0", UnavailableReason::Incompatible)),
        Ok(fake_device("1", "0x71", &applied)),
        Err(unavailable("3", UnavailableReason::Unverified)),
    ])
    .collect();

    let [Err(first), Ok(second), Err(third)] = devices.as_slice() else {
        panic!("expected both failures in their original positions");
    };
    assert_eq!(first.reason, UnavailableReason::Incompatible);
    assert_eq!(first.id.suffix, "0");
    assert_eq!(second.id().suffix, "1");
    assert_eq!(third.reason, UnavailableReason::Unverified);
    assert_eq!(third.location, "0x73");
    assert_unavailable(&apply(&mut devices, |_| true, "off").unwrap_err());
    assert!(applied.borrow().is_empty());
}

#[test]
fn applies_only_matching_devices_in_slice_order() {
    let applied = Rc::default();
    let mut devices = vec![
        Ok(DeviceHandle::new(fake_device("1", "0x71", &applied))),
        Ok(DeviceHandle::new(fake_device("3", "0x73", &applied))),
    ];
    let first = devices[0].as_ref().unwrap().summary().clone();
    let second = devices[1].as_ref().unwrap().summary().clone();
    assert_eq!(first.id.suffix, "1");
    assert_eq!(first.location, "0x71");
    assert_eq!(first.supported_modes, ["off", "pulse"]);
    assert_eq!(second.id.suffix, "3");

    let completed = apply(&mut devices, |id| id.suffix == "3", "off").unwrap();
    assert_eq!(completed, std::slice::from_ref(&second));
    assert_eq!(*applied.borrow(), ["0x73"]);

    applied.borrow_mut().clear();
    devices.reverse();
    assert_eq!(apply(&mut devices, |_| true, "off").unwrap(), [
        second, first
    ]);
    assert_eq!(*applied.borrow(), ["0x73", "0x71"]);

    applied.borrow_mut().clear();
    assert!(
        apply(&mut devices, |_| false, "invalid")
            .unwrap()
            .is_empty()
    );
    assert!(applied.borrow().is_empty());
}

#[test]
fn unverified_device_is_reported_before_an_incompatible_one() {
    let mut devices = [
        Err(unavailable("2", UnavailableReason::Incompatible)),
        Err(unavailable("3", UnavailableReason::Unverified)),
    ];
    assert_unavailable(&apply(&mut devices, |_| true, "off").unwrap_err());
}

#[test]
fn unverified_match_rejects_the_batch_before_any_write() {
    let applied = Rc::default();
    let mut devices = vec![
        Ok(DeviceHandle::new(fake_device("1", "0x71", &applied))),
        Err(unavailable("3", UnavailableReason::Unverified)),
    ];

    assert_unavailable(&apply(&mut devices, |_| true, "off").unwrap_err());
    assert_unavailable(&apply(&mut devices, |id| id.suffix == "3", "off").unwrap_err());
    assert!(applied.borrow().is_empty());

    let completed = apply(&mut devices, |id| id.suffix == "1", "off").unwrap();
    assert_eq!(completed.len(), 1);
    assert_eq!(*applied.borrow(), ["0x71"]);
}

#[test]
fn incompatible_match_fails_only_when_no_other_device_matches() {
    let applied = Rc::default();
    let mut devices = [
        Err(unavailable("3", UnavailableReason::Incompatible)),
        Ok(DeviceHandle::new(fake_device("1", "0x71", &applied))),
    ];

    assert_unavailable(&apply(&mut devices, |id| id.suffix == "3", "off").unwrap_err());
    assert!(applied.borrow().is_empty());

    assert_eq!(apply(&mut devices, |_| true, "off").unwrap().len(), 1);
    assert_eq!(*applied.borrow(), ["0x71"]);
}

#[test]
fn mixed_mode_support_rejects_before_writing_earlier_devices() {
    let applied = Rc::default();
    let mut devices = [
        Ok(DeviceHandle::new(fake_device("1", "0x71", &applied))),
        Ok(DeviceHandle::new(OffOnlyDevice {
            id_suffix: "3",
            location: "0x73",
            applied: Rc::clone(&applied),
        })),
    ];

    let error = apply(&mut devices, |_| true, "pulse").unwrap_err();
    assert!(matches!(error, crate::Error::UnsupportedMode { id, .. } if id.suffix == "3"));
    assert!(
        applied.borrow().is_empty(),
        "dram-1 must not be written when dram-3 does not support the mode"
    );
}

#[test]
fn group_apply_failure_reports_completed_device_progress_and_stops() {
    let applied = Rc::default();
    let mut failing = fake_device("2", "0x72", &applied);
    failing.fail_apply = true;
    let mut devices = [
        Ok(DeviceHandle::new(fake_device("1", "0x71", &applied))),
        Err(unavailable("4", UnavailableReason::Incompatible)),
        Ok(DeviceHandle::new(failing)),
        Ok(DeviceHandle::new(fake_device("3", "0x73", &applied))),
    ];

    let error = apply(&mut devices, |_| true, "off").unwrap_err();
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
    assert_eq!(
        error.source().unwrap().to_string(),
        "injected apply failure"
    );
    assert_eq!(*applied.borrow(), ["0x71"]);
}
