// SPDX-License-Identifier: GPL-2.0-or-later

//! ENE SMBus DRAM RGB detector and per-DIMM device driver.
//!
//! Derived from OpenRGB's `ENESMBusController` and `DetectENESMBusControllers`
//! (commit `7b1817a0b8f4c775872da178d431266484a4d582`).
//!
//! Safety invariants enforced by this driver:
//! - Never probes SPD EEPROM addresses (`0x50..=0x57`) or ENE remapping (`0x77`).
//! - Never writes persistent controller save registers (`0x80F8`, `0x80F9`).
//! - Every candidate address must pass the 16-byte ENE signature (`0xA0..=0xAF`)
//!   and must not carry the NUL-terminated `"Micron\0"` incompatible firmware
//!   marker at `0x1030` before being exposed or written.

use crate::bus::smbus::{SmbusBus, SmbusError, SmbusIo};
use crate::device::{Device, DeviceType, DynDevice, ModeInfo};
use crate::error::BoxError;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Candidate ENE SMBus addresses on DIMM SMBus ports (explicitly excludes `0x77`
/// address-remapping and `0x50..=0x57` SPD EEPROMs).
const CANDIDATE_ADDRESSES: &[u16] = &[0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76];

const ENE_SIGNATURE_START: u8 = 0xA0;
const ENE_SIGNATURE_LEN: u8 = 16;

const ENE_COMMAND_REGISTER: u8 = 0x00;
const ENE_COMMAND_VALUE: u8 = 0x01;
const ENE_COMMAND_READ: u8 = 0x81;

const ENE_REGISTER_MICRON_CHECK: u16 = 0x1030;
// Preserve the terminating NUL to match OpenRGB's strcmp(identifier, "Micron")
// compatibility check rather than rejecting identifiers that only share a prefix.
const MICRON_FIRMWARE_MARKER: &[u8] = b"Micron\0";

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

/// Lighting modes supported by an ENE SMBus DRAM controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EneMode {
    /// Disable lighting and exit direct mode.
    Off,
    /// Built-in rainbow effect.
    Rainbow,
}

impl EneMode {
    const fn writes(self) -> &'static [(u16, u8)] {
        match self {
            Self::Off => &OFF_WRITES,
            Self::Rainbow => &RAINBOW_WRITES,
        }
    }
}

impl fmt::Display for EneMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => formatter.write_str("off"),
            Self::Rainbow => formatter.write_str("rainbow"),
        }
    }
}

/// Returned when a mode string is not supported by [`EneDramDevice`].
#[derive(Debug, Eq, Error, PartialEq)]
#[error("unsupported ENE mode {0:?}; supported modes: off, rainbow")]
pub struct ParseEneModeError(String);

impl FromStr for EneMode {
    type Err = ParseEneModeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "rainbow" => Ok(Self::Rainbow),
            _ => Err(ParseEneModeError(value.to_owned())),
        }
    }
}

const SUPPORTED_MODES: &[ModeInfo] = &[
    ModeInfo {
        name: "off",
        description: "Disable DRAM lighting",
    },
    ModeInfo {
        name: "rainbow",
        description: "Built-in rainbow wave",
    },
];

#[derive(Debug, Error)]
pub(crate) enum EneError {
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
    #[error("known-incompatible Micron ENE firmware at address 0x{address:02X}")]
    IncompatibleMicronFirmware { address: u16 },
    #[error(
        "register-select write failed at 0x{address:02X}, register 0x{register:04X}, value 0x{value:02X} (after {completed_registers}/{total_registers} updates)"
    )]
    RegisterSelectWrite {
        address: u16,
        register: u16,
        value: u8,
        completed_registers: usize,
        total_registers: usize,
        #[source]
        source: BoxError,
    },
    #[error(
        "register-value write failed at 0x{address:02X}, register 0x{register:04X}, value 0x{value:02X} (after {completed_registers}/{total_registers} updates)"
    )]
    RegisterValueWrite {
        address: u16,
        register: u16,
        value: u8,
        completed_registers: usize,
        total_registers: usize,
        #[source]
        source: BoxError,
    },
}

/// One physical ENE SMBus DRAM controller at a single 7-bit SMBus address.
pub struct EneDramDevice<T> {
    address: u16,
    location: String,
    target: T,
}

impl<T: SmbusIo> EneDramDevice<T> {
    fn new(address: u16, location: String, target: T) -> Self {
        Self {
            address,
            location,
            target,
        }
    }

    fn verify_signature(&mut self) -> Result<(), EneError> {
        for offset in 0..ENE_SIGNATURE_LEN {
            let register = ENE_SIGNATURE_START + offset;
            let actual =
                self.target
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
        self.target
            .write_word_data(ENE_COMMAND_REGISTER, register.swap_bytes())
            .map_err(|source| EneError::RegisterReadSelect {
                address: self.address,
                register,
                source: Box::new(source),
            })?;
        self.target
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

    fn verify_target(&mut self) -> Result<(), EneError> {
        self.verify_signature()?;
        self.reject_incompatible_firmware()?;
        Ok(())
    }

    fn write_mode(&mut self, mode: EneMode) -> Result<(), EneError> {
        let writes = mode.writes();
        for (index, &(register, value)) in writes.iter().enumerate() {
            self.target
                .write_word_data(ENE_COMMAND_REGISTER, register.swap_bytes())
                .map_err(|source| EneError::RegisterSelectWrite {
                    address: self.address,
                    register,
                    value,
                    completed_registers: index,
                    total_registers: writes.len(),
                    source: Box::new(source),
                })?;
            self.target
                .write_byte_data(ENE_COMMAND_VALUE, value)
                .map_err(|source| EneError::RegisterValueWrite {
                    address: self.address,
                    register,
                    value,
                    completed_registers: index,
                    total_registers: writes.len(),
                    source: Box::new(source),
                })?;
        }
        Ok(())
    }
}

impl<T: SmbusIo> Device for EneDramDevice<T> {
    type Mode = EneMode;
    type ModeError = ParseEneModeError;

    fn device_type(&self) -> DeviceType {
        DeviceType::Dram
    }

    fn name(&self) -> &str {
        "ENE DRAM SMBus Controller"
    }

    fn location(&self) -> &str {
        &self.location
    }

    fn supported_modes(&self) -> &'static [ModeInfo] {
        SUPPORTED_MODES
    }

    fn verify(&mut self) -> Result<(), BoxError> {
        self.verify_target().map_err(BoxError::from)
    }

    fn apply_mode(&mut self, mode: Self::Mode) -> Result<(), BoxError> {
        self.verify_target()?;
        self.write_mode(mode).map_err(BoxError::from)
    }
}

/// Probes candidate ENE addresses on one locked DIMM SMBus and returns one
/// [`EneDramDevice`] per verified DIMM slot.
pub(crate) fn detect_on_bus(bus: &SmbusBus) -> Result<Vec<Box<dyn DynDevice>>, SmbusError> {
    detect_with_opener(|address| {
        let target = bus.open_target(address)?;
        Ok((
            format!("{} @ 0x{address:02X}", bus.path().display()),
            target,
        ))
    })
}

fn detect_with_opener<T, E, F>(mut open: F) -> Result<Vec<Box<dyn DynDevice>>, E>
where
    T: SmbusIo + 'static,
    F: FnMut(u16) -> Result<(String, T), E>,
{
    let mut devices: Vec<Box<dyn DynDevice>> = Vec::new();

    for &address in CANDIDATE_ADDRESSES {
        let (location, mut target) = open(address)?;
        // Probe byte 0 of the signature first so empty DIMM slots (ENXIO / EREMOTEIO)
        // are skipped quietly without treating unpopulated slots as errors.
        match target.read_byte_data(ENE_SIGNATURE_START) {
            Ok(0x00) => {}
            Ok(_) => continue,
            Err(error) if T::is_no_ack(&error) => continue,
            Err(_) => continue,
        }

        let mut device = EneDramDevice::new(address, location, target);
        if device.verify_target().is_ok() {
            devices.push(Box::new(device));
        }
    }

    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::{
        CANDIDATE_ADDRESSES, ENE_COMMAND_READ, ENE_COMMAND_REGISTER, ENE_COMMAND_VALUE,
        ENE_REGISTER_APPLY, ENE_REGISTER_DIRECT, ENE_REGISTER_DIRECTION, ENE_REGISTER_MICRON_CHECK,
        ENE_REGISTER_MODE, ENE_REGISTER_SPEED, ENE_SIGNATURE_LEN, ENE_SIGNATURE_START,
        EneDramDevice, EneError, EneMode, MICRON_FIRMWARE_MARKER, detect_with_opener,
    };
    use crate::bus::smbus::SmbusIo;
    use crate::device::{Device, DeviceType};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::error::Error as StdError;
    use std::fmt;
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
    enum MockError {
        NoAck,
        IoFailure,
    }

    impl fmt::Display for MockError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::NoAck => formatter.write_str("no ACK at SMBus address"),
                Self::IoFailure => formatter.write_str("injected SMBus failure"),
            }
        }
    }

    impl StdError for MockError {}

    #[derive(Default)]
    struct MockBusState {
        operations: Vec<Operation>,
        populated_addresses: Option<Vec<u16>>,
        firmware_bytes: HashMap<u16, Vec<u8>>,
        signature_override: Option<(u16, u8, u8)>,
        fail_on: Option<Operation>,
    }

    struct MockSmbus {
        address: u16,
        selected_register: Option<u16>,
        state: Rc<RefCell<MockBusState>>,
    }

    impl MockSmbus {
        fn new(address: u16, state: Rc<RefCell<MockBusState>>) -> Self {
            Self {
                address,
                selected_register: None,
                state,
            }
        }

        fn record(&self, operation: Operation) -> Result<(), MockError> {
            let mut state = self.state.borrow_mut();
            if let Some(populated) = &state.populated_addresses {
                if !populated.contains(&self.address) {
                    return Err(MockError::NoAck);
                }
            }
            let should_fail = state.fail_on.as_ref() == Some(&operation);
            state.operations.push(operation);
            if should_fail {
                Err(MockError::IoFailure)
            } else {
                Ok(())
            }
        }
    }

    impl SmbusIo for MockSmbus {
        type Error = MockError;

        fn is_no_ack(error: &Self::Error) -> bool {
            matches!(error, MockError::NoAck)
        }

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
            match state.firmware_bytes.get(&self.address) {
                Some(bytes) => Ok(offset
                    .and_then(|offset| bytes.get(offset))
                    .copied()
                    .unwrap_or(0xFF)),
                None => Ok(0xFF),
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

    fn mock_device(address: u16, state: Rc<RefCell<MockBusState>>) -> EneDramDevice<MockSmbus> {
        EneDramDevice::new(
            address,
            format!("/dev/mock-i2c @ 0x{address:02X}"),
            MockSmbus::new(address, state),
        )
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
    fn candidate_addresses_exclude_spd_and_remapping_addresses() {
        for &address in CANDIDATE_ADDRESSES {
            assert!(!(0x50..=0x57).contains(&address));
            assert_ne!(address, 0x77);
        }
    }

    #[test]
    fn modes_only_use_allowlisted_rgb_registers() {
        for mode in [EneMode::Off, EneMode::Rainbow] {
            for &(register, _) in mode.writes() {
                assert!(matches!(register, 0x8020..=0x8023 | 0x80A0));
                assert!(!matches!(register, 0x80F8 | 0x80F9));
            }
        }
    }

    #[test]
    fn off_disables_direct_mode_after_applying_off() {
        assert_eq!(
            EneMode::Off.writes(),
            [
                (ENE_REGISTER_MODE, 0x00),
                (ENE_REGISTER_APPLY, 0x01),
                (ENE_REGISTER_DIRECT, 0x00),
                (ENE_REGISTER_APPLY, 0x01),
            ]
        );
    }

    #[test]
    fn rainbow_uses_the_allowlisted_transaction_order() {
        let state = Rc::new(RefCell::new(MockBusState::default()));
        let mut device = mock_device(0x71, Rc::clone(&state));

        device.apply_mode(EneMode::Rainbow).unwrap();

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
    fn signature_mismatch_prevents_all_writes() {
        let state = Rc::new(RefCell::new(MockBusState {
            signature_override: Some((0x73, 0xA4, 0xFF)),
            ..MockBusState::default()
        }));
        let mut device = mock_device(0x73, Rc::clone(&state));

        let error = device.apply_mode(EneMode::Off).unwrap_err();
        let ene_error = error.downcast_ref::<EneError>().unwrap();
        assert!(matches!(
            ene_error,
            EneError::SignatureMismatch {
                address: 0x73,
                register: 0xA4,
                actual: 0xFF,
                expected: 0x04,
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
        let mut firmware_bytes = HashMap::new();
        firmware_bytes.insert(0x73, MICRON_FIRMWARE_MARKER.to_vec());
        let state = Rc::new(RefCell::new(MockBusState {
            firmware_bytes,
            ..MockBusState::default()
        }));
        let mut device = mock_device(0x73, Rc::clone(&state));

        let error = device.apply_mode(EneMode::Off).unwrap_err();
        let ene_error = error.downcast_ref::<EneError>().unwrap();
        assert!(matches!(
            ene_error,
            EneError::IncompatibleMicronFirmware { address: 0x73 }
        ));
        assert!(
            state
                .borrow()
                .operations
                .iter()
                .all(|operation| !matches!(operation, Operation::WriteByte { .. }))
        );
    }

    #[test]
    fn micron_prefix_without_nul_is_not_rejected() {
        let mut firmware_bytes = HashMap::new();
        firmware_bytes.insert(0x71, b"MicronX".to_vec());
        let state = Rc::new(RefCell::new(MockBusState {
            firmware_bytes,
            ..MockBusState::default()
        }));
        let mut device = mock_device(0x71, Rc::clone(&state));

        device.verify().unwrap();
    }

    #[test]
    fn write_failure_reports_partial_progress_and_stops() {
        let failed_operation = Operation::WriteByte {
            address: 0x71,
            register: ENE_COMMAND_VALUE,
            value: 0x02,
        };
        let state = Rc::new(RefCell::new(MockBusState {
            fail_on: Some(failed_operation.clone()),
            ..MockBusState::default()
        }));
        let mut device = mock_device(0x71, Rc::clone(&state));

        let error = device.apply_mode(EneMode::Rainbow).unwrap_err();
        let ene_error = error.downcast_ref::<EneError>().unwrap();
        assert!(matches!(
            ene_error,
            EneError::RegisterValueWrite {
                address: 0x71,
                register: ENE_REGISTER_SPEED,
                value: 0x02,
                completed_registers: 1,
                total_registers: 6,
                ..
            }
        ));
        assert_eq!(state.borrow().operations.last(), Some(&failed_operation));
    }

    #[test]
    fn detector_discovers_multiple_dimms_and_skips_empty_or_incompatible_slots() {
        let mut firmware_bytes = HashMap::new();
        firmware_bytes.insert(0x72, MICRON_FIRMWARE_MARKER.to_vec());
        let state = Rc::new(RefCell::new(MockBusState {
            populated_addresses: Some(vec![0x71, 0x72, 0x73]),
            firmware_bytes,
            ..MockBusState::default()
        }));

        let devices = detect_with_opener(|address| -> Result<_, MockError> {
            Ok((
                format!("/dev/mock-i2c @ 0x{address:02X}"),
                MockSmbus::new(address, Rc::clone(&state)),
            ))
        })
        .unwrap();

        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].device_type(), DeviceType::Dram);
        assert_eq!(devices[0].location(), "/dev/mock-i2c @ 0x71");
        assert_eq!(devices[1].device_type(), DeviceType::Dram);
        assert_eq!(devices[1].location(), "/dev/mock-i2c @ 0x73");
    }
}
