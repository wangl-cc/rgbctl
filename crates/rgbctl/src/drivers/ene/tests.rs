// SPDX-License-Identifier: GPL-2.0-or-later

use super::{
    ENE_COMMAND_READ, ENE_COMMAND_REGISTER, ENE_COMMAND_VALUE, ENE_REGISTER_APPLY,
    ENE_REGISTER_DIRECT, ENE_REGISTER_DIRECTION, ENE_REGISTER_MICRON_CHECK, ENE_REGISTER_MODE,
    ENE_REGISTER_SPEED, ENE_SIGNATURE_LEN, ENE_SIGNATURE_START, EneApplyError, EneController,
    EneDriver, EneError, MICRON_FIRMWARE_MARKER, SmbusIo,
};
use crate::model::Mode;
use std::cell::RefCell;
use std::error::Error as StdError;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Operation {
    Read {
        address: u16,
        register: u8,
    },
    WriteWord {
        address: u16,
        register: u8,
        value: u16,
    },
    WriteByte {
        address: u16,
        register: u8,
        value: u8,
    },
}

#[derive(Debug)]
struct MockError;

impl fmt::Display for MockError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("injected SMBus failure")
    }
}

impl StdError for MockError {}

#[derive(Default)]
struct MockState {
    operations: Vec<Operation>,
    firmware_bytes: Option<(u16, Vec<u8>)>,
    signature_override: Option<(u16, u8, u8)>,
    fail_on: Option<Operation>,
}

struct MockSmbus {
    address: u16,
    selected_register: Option<u16>,
    state: Rc<RefCell<MockState>>,
}

impl MockSmbus {
    fn record(&self, operation: Operation) -> Result<(), MockError> {
        let mut state = self.state.borrow_mut();
        let should_fail = state.fail_on.as_ref() == Some(&operation);
        state.operations.push(operation);
        if should_fail { Err(MockError) } else { Ok(()) }
    }
}

impl SmbusIo for MockSmbus {
    type Error = MockError;

    fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error> {
        self.record(Operation::Read {
            address: self.address,
            register,
        })?;
        let state = self.state.borrow();
        if register != ENE_COMMAND_READ {
            return match state.signature_override {
                Some((address, overridden_register, value))
                    if address == self.address && overridden_register == register =>
                {
                    Ok(value)
                }
                _ => Ok(register - ENE_SIGNATURE_START),
            };
        }

        let selected_register = self
            .selected_register
            .expect("register read should follow register selection");
        let offset = selected_register
            .checked_sub(ENE_REGISTER_MICRON_CHECK)
            .map(usize::from);
        match &state.firmware_bytes {
            Some((address, bytes)) if *address == self.address => Ok(offset
                .and_then(|offset| bytes.get(offset))
                .copied()
                .unwrap_or(0xFF)),
            _ => Ok(0xFF),
        }
    }

    fn write_word_data(&mut self, register: u8, value: u16) -> Result<(), Self::Error> {
        self.record(Operation::WriteWord {
            address: self.address,
            register,
            value,
        })?;
        if register == ENE_COMMAND_REGISTER {
            self.selected_register = Some(value.swap_bytes());
        }
        Ok(())
    }

    fn write_byte_data(&mut self, register: u8, value: u8) -> Result<(), Self::Error> {
        self.record(Operation::WriteByte {
            address: self.address,
            register,
            value,
        })
    }
}

fn mock_driver(addresses: &[u16], state: Rc<RefCell<MockState>>) -> EneDriver<MockSmbus, ()> {
    EneDriver {
        path: PathBuf::from("/dev/mock-i2c"),
        controllers: addresses
            .iter()
            .copied()
            .map(|address| EneController {
                address,
                device: MockSmbus {
                    address,
                    selected_register: None,
                    state: Rc::clone(&state),
                },
            })
            .collect(),
        _bus_lock: (),
    }
}

fn signature_reads(address: u16) -> impl Iterator<Item = Operation> {
    (0..ENE_SIGNATURE_LEN).map(move |offset| Operation::Read {
        address,
        register: ENE_SIGNATURE_START + offset,
    })
}

fn firmware_read(address: u16, register: u16) -> [Operation; 2] {
    [
        Operation::WriteWord {
            address,
            register: ENE_COMMAND_REGISTER,
            value: register.swap_bytes(),
        },
        Operation::Read {
            address,
            register: ENE_COMMAND_READ,
        },
    ]
}

#[test]
fn modes_only_use_allowlisted_rgb_registers() {
    for mode in [Mode::Off, Mode::Rainbow] {
        for &(register, _) in EneDriver::<MockSmbus, ()>::writes_for_mode(mode) {
            assert!(matches!(register, 0x8020..=0x8023 | 0x80A0));
            assert!(!matches!(register, 0x80F8 | 0x80F9));
        }
    }
}

#[test]
fn off_disables_direct_mode_after_applying_off() {
    assert_eq!(
        EneDriver::<MockSmbus, ()>::writes_for_mode(Mode::Off),
        [
            (ENE_REGISTER_MODE, 0x00),
            (ENE_REGISTER_APPLY, 0x01),
            (ENE_REGISTER_DIRECT, 0x00),
            (ENE_REGISTER_APPLY, 0x01),
        ]
    );
}

#[test]
fn target_label_preserves_cli_output() {
    assert_eq!(
        EneDriver::<MockSmbus, ()>::format_target_label(&[0x71, 0x73]),
        "ENE 0x71, 0x73"
    );
}

#[test]
fn rainbow_uses_the_allowlisted_transaction_order() {
    let state = Rc::new(RefCell::new(MockState::default()));
    let mut driver = mock_driver(&[0x71], Rc::clone(&state));

    driver.apply_mode(Mode::Rainbow).unwrap();

    let mut expected = signature_reads(0x71).collect::<Vec<_>>();
    expected.extend(firmware_read(0x71, ENE_REGISTER_MICRON_CHECK));
    for (register, value) in [
        (ENE_REGISTER_MODE, 0x05),
        (ENE_REGISTER_SPEED, 0x02),
        (ENE_REGISTER_DIRECTION, 0x00),
        (ENE_REGISTER_APPLY, 0x01),
        (ENE_REGISTER_DIRECT, 0x00),
        (ENE_REGISTER_APPLY, 0x01),
    ] {
        expected.push(Operation::WriteWord {
            address: 0x71,
            register: ENE_COMMAND_REGISTER,
            value: register.swap_bytes(),
        });
        expected.push(Operation::WriteByte {
            address: 0x71,
            register: ENE_COMMAND_VALUE,
            value,
        });
    }
    assert_eq!(state.borrow().operations, expected);
}

#[test]
fn any_signature_mismatch_prevents_all_writes() {
    let state = Rc::new(RefCell::new(MockState {
        signature_override: Some((0x73, 0xA4, 0xFF)),
        ..MockState::default()
    }));
    let mut driver = mock_driver(&[0x71, 0x73], Rc::clone(&state));

    let error = driver.apply_mode(Mode::Off).unwrap_err();

    assert!(matches!(
        error,
        EneApplyError::Preflight {
            source: EneError::SignatureMismatch {
                address: 0x73,
                register: 0xA4,
                actual: 0xFF,
                expected: 0x04,
            }
        }
    ));
    assert!(
        state
            .borrow()
            .operations
            .iter()
            .all(|operation| matches!(operation, Operation::Read { .. }))
    );
}

#[test]
fn signature_read_failure_prevents_all_writes() {
    let failed_operation = Operation::Read {
        address: 0x73,
        register: 0xA2,
    };
    let state = Rc::new(RefCell::new(MockState {
        fail_on: Some(failed_operation),
        ..MockState::default()
    }));
    let mut driver = mock_driver(&[0x71, 0x73], Rc::clone(&state));

    let error = driver.apply_mode(Mode::Off).unwrap_err();

    assert!(matches!(
        error,
        EneApplyError::Preflight {
            source: EneError::SignatureRead {
                address: 0x73,
                register: 0xA2,
                ..
            }
        }
    ));
    assert!(
        state
            .borrow()
            .operations
            .iter()
            .all(|operation| matches!(operation, Operation::Read { .. }))
    );
}

#[test]
fn micron_firmware_is_rejected_before_state_writes() {
    let state = Rc::new(RefCell::new(MockState {
        firmware_bytes: Some((0x73, MICRON_FIRMWARE_MARKER.to_vec())),
        ..MockState::default()
    }));
    let mut driver = mock_driver(&[0x71, 0x73], Rc::clone(&state));

    let error = driver.apply_mode(Mode::Off).unwrap_err();

    assert!(matches!(
        error,
        EneApplyError::Preflight {
            source: EneError::IncompatibleMicronFirmware { address: 0x73 }
        }
    ));
    let mut expected = signature_reads(0x71)
        .chain(signature_reads(0x73))
        .collect::<Vec<_>>();
    expected.extend(firmware_read(0x71, ENE_REGISTER_MICRON_CHECK));
    for offset in 0..MICRON_FIRMWARE_MARKER.len() {
        expected.extend(firmware_read(
            0x73,
            ENE_REGISTER_MICRON_CHECK + offset as u16,
        ));
    }
    assert_eq!(state.borrow().operations, expected);
}

#[test]
fn micron_prefix_without_nul_is_not_rejected() {
    let state = Rc::new(RefCell::new(MockState {
        firmware_bytes: Some((0x71, b"MicronX".to_vec())),
        ..MockState::default()
    }));
    let mut driver = mock_driver(&[0x71], Rc::clone(&state));

    driver.verify_targets().unwrap();

    let mut expected = signature_reads(0x71).collect::<Vec<_>>();
    for offset in 0..MICRON_FIRMWARE_MARKER.len() {
        expected.extend(firmware_read(
            0x71,
            ENE_REGISTER_MICRON_CHECK + offset as u16,
        ));
    }
    assert_eq!(state.borrow().operations, expected);
}

#[test]
fn firmware_marker_read_failure_prevents_state_writes() {
    let failed_operation = Operation::Read {
        address: 0x71,
        register: ENE_COMMAND_READ,
    };
    let state = Rc::new(RefCell::new(MockState {
        fail_on: Some(failed_operation.clone()),
        ..MockState::default()
    }));
    let mut driver = mock_driver(&[0x71], Rc::clone(&state));

    let error = driver.apply_mode(Mode::Off).unwrap_err();

    assert!(matches!(
        error,
        EneApplyError::Preflight {
            source: EneError::RegisterRead {
                address: 0x71,
                register: ENE_REGISTER_MICRON_CHECK,
                ..
            }
        }
    ));
    let operations = &state.borrow().operations;
    assert_eq!(operations.last(), Some(&failed_operation));
    assert!(
        operations
            .iter()
            .all(|operation| !matches!(operation, Operation::WriteByte { .. }))
    );
}

#[test]
fn write_failure_reports_partial_progress_and_stops() {
    let failed_operation = Operation::WriteByte {
        address: 0x71,
        register: ENE_COMMAND_VALUE,
        value: 0x02,
    };
    let state = Rc::new(RefCell::new(MockState {
        fail_on: Some(failed_operation.clone()),
        ..MockState::default()
    }));
    let mut driver = mock_driver(&[0x71], Rc::clone(&state));

    let error = driver.apply_mode(Mode::Rainbow).unwrap_err();

    assert!(matches!(
        error,
        EneApplyError::Write {
            completed_targets: 0,
            total_targets: 1,
            completed_registers: 1,
            total_registers: 6,
            source: EneError::RegisterValueWrite {
                address: 0x71,
                register: ENE_REGISTER_SPEED,
                value: 0x02,
                ..
            },
        }
    ));
    let operations = &state.borrow().operations;
    assert_eq!(operations.last(), Some(&failed_operation));
    assert_eq!(operations.len(), usize::from(ENE_SIGNATURE_LEN) + 6);
}

#[test]
fn second_target_select_failure_reports_completed_first_target() {
    let failed_operation = Operation::WriteWord {
        address: 0x73,
        register: ENE_COMMAND_REGISTER,
        value: ENE_REGISTER_MODE.swap_bytes(),
    };
    let state = Rc::new(RefCell::new(MockState {
        fail_on: Some(failed_operation.clone()),
        ..MockState::default()
    }));
    let mut driver = mock_driver(&[0x71, 0x73], Rc::clone(&state));

    let error = driver.apply_mode(Mode::Off).unwrap_err();

    assert!(matches!(
        error,
        EneApplyError::Write {
            completed_targets: 1,
            total_targets: 2,
            completed_registers: 0,
            total_registers: 4,
            source: EneError::RegisterSelectWrite {
                address: 0x73,
                register: ENE_REGISTER_MODE,
                value: 0x00,
                ..
            },
        }
    ));
    let operations = &state.borrow().operations;
    assert_eq!(operations.last(), Some(&failed_operation));
    assert_eq!(operations.len(), usize::from(ENE_SIGNATURE_LEN) * 2 + 13);
}
