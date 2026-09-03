// SPDX-License-Identifier: GPL-2.0-or-later

//! Fixed-target access to allowlisted ENE DRAM RGB controllers.
//!
//! This backend has no bus scan, force-address operation, SPD access, ENE
//! address remapping, or persistent controller write.
//! Firmware compatibility reads select an internal ENE register but never
//! write the command-value register used to change lighting state.

use crate::domain::State;
use i2cdev::core::I2CDevice;
use i2cdev::linux::{LinuxI2CDevice, LinuxI2CError};
use std::error::Error as StdError;
use std::path::{Path, PathBuf};
use thiserror::Error;

const ENE_SIGNATURE_START: u8 = 0xA0;
const ENE_SIGNATURE_LEN: u8 = 16;

const ENE_COMMAND_REGISTER: u8 = 0x00;
const ENE_COMMAND_VALUE: u8 = 0x01;
const ENE_COMMAND_READ: u8 = 0x81;
const ENE_REGISTER_MICRON_CHECK: u16 = 0x1030;
const MICRON_FIRMWARE_MARKER: &[u8] = b"Micron\0";
// Preserve the terminating NUL to match OpenRGB's strcmp(identifier, "Micron")
// compatibility check rather than rejecting identifiers with that prefix.
const ENE_REGISTER_DIRECT: u16 = 0x8020;
const ENE_REGISTER_MODE: u16 = 0x8021;
const ENE_REGISTER_SPEED: u16 = 0x8022;
const ENE_REGISTER_DIRECTION: u16 = 0x8023;
const ENE_REGISTER_APPLY: u16 = 0x80A0;

const OFF_WRITES: [(u16, u8); 4] = [
    (ENE_REGISTER_MODE, 0x00),
    (ENE_REGISTER_APPLY, 0x01),
    (ENE_REGISTER_DIRECT, 0x00),
    (ENE_REGISTER_APPLY, 0x01),
];
const RAINBOW_WRITES: [(u16, u8); 6] = [
    (ENE_REGISTER_MODE, 0x05),
    (ENE_REGISTER_SPEED, 0x02),
    (ENE_REGISTER_DIRECTION, 0x00),
    (ENE_REGISTER_APPLY, 0x01),
    (ENE_REGISTER_DIRECT, 0x00),
    (ENE_REGISTER_APPLY, 0x01),
];

type BoxError = Box<dyn StdError + Send + Sync + 'static>;

#[derive(Debug, Error)]
pub(super) enum EneError {
    #[error("cannot open {} at fixed address 0x{address:02X}", path.display())]
    Open {
        path: PathBuf,
        address: u16,
        #[source]
        source: LinuxI2CError,
    },
    #[error("read failed at 0x{address:02X}, signature register 0x{register:02X}")]
    SignatureRead {
        address: u16,
        register: u8,
        #[source]
        source: BoxError,
    },
    #[error(
        "ENE signature mismatch at 0x{address:02X}, register 0x{register:02X}: got 0x{actual:02X}, expected 0x{expected:02X}"
    )]
    SignatureMismatch {
        address: u16,
        register: u8,
        actual: u8,
        expected: u8,
    },
    #[error(
        "register-select write failed at 0x{address:02X} while reading register 0x{register:04X}"
    )]
    RegisterReadSelect {
        address: u16,
        register: u16,
        #[source]
        source: BoxError,
    },
    #[error("register read failed at 0x{address:02X}, register 0x{register:04X}")]
    RegisterRead {
        address: u16,
        register: u16,
        #[source]
        source: BoxError,
    },
    #[error("known-incompatible Micron ENE firmware at fixed address 0x{address:02X}")]
    IncompatibleMicronFirmware { address: u16 },
    #[error(
        "register-select write failed at 0x{address:02X}, register 0x{register:04X}, value 0x{value:02X}"
    )]
    RegisterSelectWrite {
        address: u16,
        register: u16,
        value: u8,
        #[source]
        source: BoxError,
    },
    #[error(
        "register-value write failed at 0x{address:02X}, register 0x{register:04X}, value 0x{value:02X}"
    )]
    RegisterValueWrite {
        address: u16,
        register: u16,
        value: u8,
        #[source]
        source: BoxError,
    },
}

#[derive(Debug, Error)]
pub(super) enum ApplyError {
    #[error("preflight failed; no state writes attempted")]
    Preflight {
        #[source]
        source: EneError,
    },
    #[error(
        "write failed after {completed_targets}/{total_targets} complete targets and {completed_registers}/{total_registers} complete register updates on the current target; device state may be partial"
    )]
    Write {
        completed_targets: usize,
        total_targets: usize,
        completed_registers: usize,
        total_registers: usize,
        #[source]
        source: EneError,
    },
}

pub(super) trait SmbusIo {
    type Error: StdError + Send + Sync + 'static;

    fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error>;
    fn write_word_data(&mut self, register: u8, value: u16) -> Result<(), Self::Error>;
    fn write_byte_data(&mut self, register: u8, value: u8) -> Result<(), Self::Error>;
}

impl SmbusIo for LinuxI2CDevice {
    type Error = LinuxI2CError;

    fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error> {
        self.smbus_read_byte_data(register)
    }

    fn write_word_data(&mut self, register: u8, value: u16) -> Result<(), Self::Error> {
        self.smbus_write_word_data(register, value)
    }

    fn write_byte_data(&mut self, register: u8, value: u8) -> Result<(), Self::Error> {
        self.smbus_write_byte_data(register, value)
    }
}

struct EneController<D> {
    address: u16,
    device: D,
}

impl EneController<LinuxI2CDevice> {
    fn open(path: &Path, address: u16) -> Result<Self, EneError> {
        let device = LinuxI2CDevice::new(path, address).map_err(|source| EneError::Open {
            path: path.to_owned(),
            address,
            source,
        })?;
        Ok(Self { address, device })
    }
}

impl<D: SmbusIo> EneController<D> {
    fn verify_signature(&mut self) -> Result<(), EneError> {
        for offset in 0..ENE_SIGNATURE_LEN {
            let register = ENE_SIGNATURE_START + offset;
            let actual =
                self.device
                    .read_byte_data(register)
                    .map_err(|source| EneError::SignatureRead {
                        address: self.address,
                        register,
                        source: Box::new(source),
                    })?;

            if actual != offset {
                return Err(EneError::SignatureMismatch {
                    address: self.address,
                    register,
                    actual,
                    expected: offset,
                });
            }
        }
        Ok(())
    }

    fn read_register(&mut self, register: u16) -> Result<u8, EneError> {
        self.device
            .write_word_data(ENE_COMMAND_REGISTER, register.swap_bytes())
            .map_err(|source| EneError::RegisterReadSelect {
                address: self.address,
                register,
                source: Box::new(source),
            })?;
        self.device
            .read_byte_data(ENE_COMMAND_READ)
            .map_err(|source| EneError::RegisterRead {
                address: self.address,
                register,
                source: Box::new(source),
            })
    }

    fn reject_incompatible_firmware(&mut self) -> Result<(), EneError> {
        for (offset, &expected) in MICRON_FIRMWARE_MARKER.iter().enumerate() {
            let register = ENE_REGISTER_MICRON_CHECK + offset as u16;
            if self.read_register(register)? != expected {
                return Ok(());
            }
        }
        Err(EneError::IncompatibleMicronFirmware {
            address: self.address,
        })
    }

    fn write_register(&mut self, register: u16, value: u8) -> Result<(), EneError> {
        self.device
            .write_word_data(ENE_COMMAND_REGISTER, register.swap_bytes())
            .map_err(|source| EneError::RegisterSelectWrite {
                address: self.address,
                register,
                value,
                source: Box::new(source),
            })?;
        self.device
            .write_byte_data(ENE_COMMAND_VALUE, value)
            .map_err(|source| EneError::RegisterValueWrite {
                address: self.address,
                register,
                value,
                source: Box::new(source),
            })
    }
}

pub(super) struct EneBackend<D = LinuxI2CDevice> {
    path: PathBuf,
    controllers: Vec<EneController<D>>,
}

impl<D> EneBackend<D> {
    fn writes_for_state(state: &State) -> &'static [(u16, u8)] {
        match state {
            State::Off => &OFF_WRITES,
            State::Rainbow => &RAINBOW_WRITES,
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn target_label(&self) -> String {
        Self::format_target_label(
            &self
                .controllers
                .iter()
                .map(|controller| controller.address)
                .collect::<Vec<_>>(),
        )
    }

    fn format_target_label(addresses: &[u16]) -> String {
        format!(
            "ENE {}",
            addresses
                .iter()
                .map(|address| format!("0x{address:02X}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

impl EneBackend<LinuxI2CDevice> {
    pub(super) fn open(path: PathBuf, addresses: &[u16]) -> Result<Self, EneError> {
        let controllers = addresses
            .iter()
            .copied()
            .map(|address| EneController::open(&path, address))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self { path, controllers })
    }
}

impl<D: SmbusIo> EneBackend<D> {
    pub(super) fn verify(&mut self) -> Result<(), EneError> {
        for controller in &mut self.controllers {
            controller.verify_signature()?;
        }
        for controller in &mut self.controllers {
            controller.reject_incompatible_firmware()?;
        }
        Ok(())
    }

    pub(super) fn apply(&mut self, state: State) -> Result<(), ApplyError> {
        self.verify()
            .map_err(|source| ApplyError::Preflight { source })?;
        let writes = Self::writes_for_state(&state);
        let total_targets = self.controllers.len();
        for (controller_index, controller) in self.controllers.iter_mut().enumerate() {
            for (write_index, &(register, value)) in writes.iter().enumerate() {
                controller
                    .write_register(register, value)
                    .map_err(|source| ApplyError::Write {
                        completed_targets: controller_index,
                        total_targets,
                        completed_registers: write_index,
                        total_registers: writes.len(),
                        source,
                    })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ApplyError, ENE_COMMAND_READ, ENE_COMMAND_REGISTER, ENE_COMMAND_VALUE, ENE_REGISTER_APPLY,
        ENE_REGISTER_DIRECT, ENE_REGISTER_DIRECTION, ENE_REGISTER_MICRON_CHECK, ENE_REGISTER_MODE,
        ENE_REGISTER_SPEED, ENE_SIGNATURE_LEN, ENE_SIGNATURE_START, EneBackend, EneController,
        EneError, MICRON_FIRMWARE_MARKER, SmbusIo,
    };
    use crate::domain::State;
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

    fn mock_backend(addresses: &[u16], state: Rc<RefCell<MockState>>) -> EneBackend<MockSmbus> {
        EneBackend {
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
    fn states_only_use_allowlisted_rgb_registers() {
        for state in [State::Off, State::Rainbow] {
            for &(register, _) in EneBackend::<MockSmbus>::writes_for_state(&state) {
                assert!(matches!(register, 0x8020..=0x8023 | 0x80A0));
                assert!(!matches!(register, 0x80F8 | 0x80F9));
            }
        }
    }

    #[test]
    fn off_disables_direct_mode_after_applying_off() {
        assert_eq!(
            EneBackend::<MockSmbus>::writes_for_state(&State::Off),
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
            EneBackend::<MockSmbus>::format_target_label(&[0x71, 0x73]),
            "ENE 0x71, 0x73"
        );
    }

    #[test]
    fn rainbow_uses_the_allowlisted_transaction_order() {
        let state = Rc::new(RefCell::new(MockState::default()));
        let mut backend = mock_backend(&[0x71], Rc::clone(&state));

        backend.apply(State::Rainbow).unwrap();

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
        let mut backend = mock_backend(&[0x71, 0x73], Rc::clone(&state));

        let error = backend.apply(State::Off).unwrap_err();

        assert!(matches!(
            error,
            ApplyError::Preflight {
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
        let mut backend = mock_backend(&[0x71, 0x73], Rc::clone(&state));

        let error = backend.apply(State::Off).unwrap_err();

        assert!(matches!(
            error,
            ApplyError::Preflight {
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
        let mut backend = mock_backend(&[0x71, 0x73], Rc::clone(&state));

        let error = backend.apply(State::Off).unwrap_err();

        assert!(matches!(
            error,
            ApplyError::Preflight {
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
        let mut backend = mock_backend(&[0x71], Rc::clone(&state));

        backend.verify().unwrap();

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
        let mut backend = mock_backend(&[0x71], Rc::clone(&state));

        let error = backend.apply(State::Off).unwrap_err();

        assert!(matches!(
            error,
            ApplyError::Preflight {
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
        let mut backend = mock_backend(&[0x71], Rc::clone(&state));

        let error = backend.apply(State::Rainbow).unwrap_err();

        assert!(matches!(
            error,
            ApplyError::Write {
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
        let mut backend = mock_backend(&[0x71, 0x73], Rc::clone(&state));

        let error = backend.apply(State::Off).unwrap_err();

        assert!(matches!(
            error,
            ApplyError::Write {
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
}
