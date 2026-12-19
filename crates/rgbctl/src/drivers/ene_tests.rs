use std::{cell::RefCell, collections::HashMap, error::Error as StdError, fmt, rc::Rc};

use super::{
    CANDIDATE_ADDRESSES, ENE_COMMAND_READ, ENE_COMMAND_REGISTER, ENE_COMMAND_VALUE,
    ENE_REGISTER_APPLY, ENE_REGISTER_DIRECT, ENE_REGISTER_DIRECTION, ENE_REGISTER_MICRON_CHECK,
    ENE_REGISTER_MODE, ENE_REGISTER_SPEED, ENE_SIGNATURE_START, EneDramDevice, EneError, EneMode,
    MICRON_FIRMWARE_MARKER,
};
use crate::{
    bus::smbus::SmbusIo,
    device::{Device, DeviceType, UnavailableDevice, UnavailableReason},
};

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

    fn is_no_response(error: &Self::Error) -> bool {
        matches!(error, MockError::NoAck)
    }
}

fn mock_device(address: u16, state: Rc<RefCell<MockBusState>>) -> EneDramDevice<MockSmbus> {
    EneDramDevice::new(
        address,
        format!("/dev/mock-i2c @ 0x{address:02X}"),
        MockSmbus::new(address, state),
    )
}

/// Expected signature reads, written out so that they do not follow the driver's constants.
fn signature_reads(address: u16) -> impl Iterator<Item = Operation> {
    (0xA0..=0xAF).map(move |register| Operation::Read { address, register })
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

fn register_write_ops(address: u16, writes: &[(u16, u8)]) -> Vec<Operation> {
    let mut ops = Vec::new();
    for &(register, value) in writes {
        ops.push(Operation::WriteWord {
            address,
            register: ENE_COMMAND_REGISTER,
            value: register.swap_bytes(),
        });
        ops.push(Operation::WriteByte {
            address,
            register: ENE_COMMAND_VALUE,
            value,
        });
    }
    ops
}

#[test]
fn candidate_addresses_exclude_spd_and_remapping_addresses() {
    for &address in CANDIDATE_ADDRESSES {
        assert!(!(0x50..=0x57).contains(&address));
        assert_ne!(address, 0x77);
    }
}

#[test]
fn off_and_rainbow_issue_expected_volatile_register_sequences() {
    for (mode, expected_writes) in [
        (
            EneMode::Off,
            &[
                (ENE_REGISTER_MODE, 0x00),
                (ENE_REGISTER_APPLY, 0x01),
                (ENE_REGISTER_DIRECT, 0x00),
                (ENE_REGISTER_APPLY, 0x01),
            ][..],
        ),
        (
            EneMode::Rainbow,
            &[
                (ENE_REGISTER_MODE, 0x05),
                (ENE_REGISTER_SPEED, 0x02),
                (ENE_REGISTER_DIRECTION, 0x00),
                (ENE_REGISTER_APPLY, 0x01),
                (ENE_REGISTER_DIRECT, 0x00),
                (ENE_REGISTER_APPLY, 0x01),
            ][..],
        ),
    ] {
        let state = Rc::new(RefCell::new(MockBusState::default()));
        let mut device = mock_device(0x71, Rc::clone(&state));
        device.apply_mode(mode).unwrap();

        let operations = &state.borrow().operations;
        assert_eq!(*operations, register_write_ops(0x71, expected_writes));
        // Ensure no persistent NVM save register (0x80F8 / 0x80F9) is ever selected.
        assert!(!operations.iter().any(|op| {
            matches!(
                op,
                Operation::WriteWord { value, .. }
                    if value.swap_bytes() == 0x80F8 || value.swap_bytes() == 0x80F9
            )
        }));
    }
}

type Candidate = Result<EneDramDevice<MockSmbus>, UnavailableDevice>;

fn partition(
    candidates: Vec<Candidate>,
) -> (Vec<EneDramDevice<MockSmbus>>, Vec<UnavailableDevice>) {
    let mut devices = Vec::new();
    let mut unavailable = Vec::new();
    for candidate in candidates {
        match candidate {
            Ok(device) => devices.push(device),
            Err(device) => unavailable.push(device),
        }
    }
    (devices, unavailable)
}

fn detect_mock(
    state: &Rc<RefCell<MockBusState>>,
) -> (Vec<EneDramDevice<MockSmbus>>, Vec<UnavailableDevice>) {
    partition(
        EneDramDevice::detect_in("/dev/mock-i2c", |address| -> Result<_, MockError> {
            Ok(Some(MockSmbus::new(address, Rc::clone(state))))
        })
        .unwrap(),
    )
}

#[test]
fn signature_mismatch_skips_device_before_any_indirect_register_write() {
    let state = Rc::new(RefCell::new(MockBusState {
        populated_addresses: Some(vec![0x73]),
        signature_override: Some((0x73, 0xA4, 0xFF)),
        ..MockBusState::default()
    }));

    let (devices, unavailable) = detect_mock(&state);

    assert!(devices.is_empty());
    assert!(unavailable.is_empty(), "foreign devices must be ignored");
    assert!(
        state
            .borrow()
            .operations
            .iter()
            .all(|operation| matches!(operation, Operation::Read { .. })),
        "failed signature check must never emit WriteWord or WriteByte"
    );
}

#[test]
fn micron_firmware_is_rejected_during_detection_without_state_writes() {
    let mut firmware_bytes = HashMap::new();
    firmware_bytes.insert(0x73, MICRON_FIRMWARE_MARKER.to_vec());
    let state = Rc::new(RefCell::new(MockBusState {
        populated_addresses: Some(vec![0x71, 0x73]),
        firmware_bytes,
        ..MockBusState::default()
    }));

    let (devices, unavailable) = detect_mock(&state);

    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id_suffix(), "1");
    assert_eq!(unavailable.len(), 1);
    assert_eq!(unavailable[0].id.suffix, "3");
    assert_eq!(unavailable[0].location, "/dev/mock-i2c @ 0x73");
    assert_eq!(unavailable[0].reason, UnavailableReason::Incompatible);

    let mut expected = signature_reads(0x71).collect::<Vec<_>>();
    expected.extend(firmware_read(0x71, ENE_REGISTER_MICRON_CHECK));
    expected.extend(signature_reads(0x73));
    for offset in 0..MICRON_FIRMWARE_MARKER.len() {
        expected.extend(firmware_read(
            0x73,
            ENE_REGISTER_MICRON_CHECK + offset as u16,
        ));
    }
    assert_eq!(state.borrow().operations, expected);
}

#[test]
fn micron_prefix_without_nul_is_accepted_by_detector() {
    let mut firmware_bytes = HashMap::new();
    firmware_bytes.insert(0x71, b"MicronX".to_vec());
    let state = Rc::new(RefCell::new(MockBusState {
        populated_addresses: Some(vec![0x71]),
        firmware_bytes,
        ..MockBusState::default()
    }));

    let (devices, unavailable) = detect_mock(&state);

    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id_suffix(), "1");
    assert!(unavailable.is_empty());
}

#[test]
fn failed_transfers_report_an_unverified_device_without_state_writes() {
    for (failed_operation, message) in [
        (
            Operation::Read {
                address: 0x73,
                register: ENE_SIGNATURE_START,
            },
            "signature read failed at 0x73, register 0xA0",
        ),
        (
            Operation::Read {
                address: 0x73,
                register: 0xA8,
            },
            "signature read failed at 0x73, register 0xA8",
        ),
        (
            Operation::WriteWord {
                address: 0x73,
                register: ENE_COMMAND_REGISTER,
                value: ENE_REGISTER_MICRON_CHECK.swap_bytes(),
            },
            "firmware register-select failed at 0x73, register 0x1030",
        ),
        (
            Operation::Read {
                address: 0x73,
                register: ENE_COMMAND_READ,
            },
            "firmware read failed at 0x73, register 0x1030",
        ),
    ] {
        let state = Rc::new(RefCell::new(MockBusState {
            populated_addresses: Some(vec![0x71, 0x73]),
            fail_on: Some(failed_operation.clone()),
            ..MockBusState::default()
        }));

        let (devices, unavailable) = detect_mock(&state);

        assert_eq!(devices.len(), 1, "{message}");
        assert_eq!(devices[0].id_suffix(), "1");
        assert_eq!(unavailable.len(), 1, "{message}");
        assert_eq!(unavailable[0].id.suffix, "3");
        assert_eq!(unavailable[0].reason, UnavailableReason::Unverified);
        assert_eq!(unavailable[0].source.to_string(), message);
        assert_eq!(
            unavailable[0].source.source().unwrap().to_string(),
            "injected SMBus failure"
        );
        // Addresses after 0x73 are empty, so nothing may follow the failed transfer.
        assert_eq!(state.borrow().operations.last(), Some(&failed_operation));
    }
}

#[test]
fn device_that_stops_responding_after_its_first_answer_is_unverified() {
    struct Vanishing(u8);

    impl SmbusIo for Vanishing {
        type Error = MockError;

        fn read_byte_data(&mut self, register: u8) -> Result<u8, Self::Error> {
            self.0 += 1;
            if self.0 == 1 {
                Ok(register - ENE_SIGNATURE_START)
            } else {
                Err(MockError::NoAck)
            }
        }

        fn write_word_data(&mut self, _: u8, _: u16) -> Result<(), Self::Error> {
            panic!("an unverified device must not be written")
        }

        fn write_byte_data(&mut self, _: u8, _: u8) -> Result<(), Self::Error> {
            panic!("an unverified device must not be written")
        }

        fn is_no_response(error: &Self::Error) -> bool {
            MockSmbus::is_no_response(error)
        }
    }

    let candidates = EneDramDevice::detect_in("/dev/mock-i2c", |address| -> Result<_, MockError> {
        Ok((address == 0x71).then_some(Vanishing(0)))
    })
    .unwrap();

    assert_eq!(candidates.len(), 1);
    let device = candidates.into_iter().next().unwrap().err().unwrap();
    assert_eq!(device.id.suffix, "1");
    assert_eq!(device.reason, UnavailableReason::Unverified);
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
    assert!(matches!(ene_error, EneError::RegisterValueWrite {
        address: 0x71,
        register: ENE_REGISTER_SPEED,
        value: 0x02,
        completed_registers: 1,
        total_registers: 6,
        ..
    }));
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

    let (devices, unavailable) = detect_mock(&state);

    assert_eq!(unavailable.len(), 1);
    assert_eq!(unavailable[0].id.suffix, "2");
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].device_type(), DeviceType::Dram);
    assert_eq!(devices[0].id_suffix(), "1");
    assert_eq!(devices[0].location(), "/dev/mock-i2c @ 0x71");
    assert_eq!(devices[1].device_type(), DeviceType::Dram);
    assert_eq!(devices[1].id_suffix(), "3");
    assert_eq!(devices[1].location(), "/dev/mock-i2c @ 0x73");
}

#[test]
fn skips_kernel_owned_busy_addresses_without_aborting_detection() {
    let state = Rc::new(RefCell::new(MockBusState {
        populated_addresses: Some(vec![0x71, 0x73]),
        ..MockBusState::default()
    }));

    let (devices, unavailable) = partition(
        EneDramDevice::detect_in("/dev/mock-i2c", |address| -> Result<_, MockError> {
            if address == 0x70 {
                Ok(None)
            } else {
                Ok(Some(MockSmbus::new(address, Rc::clone(&state))))
            }
        })
        .unwrap(),
    );

    assert!(unavailable.is_empty());
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].id_suffix(), "1");
    assert_eq!(devices[1].id_suffix(), "3");
    assert!(
        !state.borrow().operations.iter().any(|operation| matches!(
            operation,
            Operation::Read { address: 0x70, .. }
                | Operation::WriteWord { address: 0x70, .. }
                | Operation::WriteByte { address: 0x70, .. }
        )),
        "busy address 0x70 must not receive any SMBus I/O"
    );
}

#[test]
fn propagates_non_busy_open_errors() {
    let state = Rc::new(RefCell::new(MockBusState::default()));

    let error = EneDramDevice::detect_in("/dev/mock-i2c", |address| -> Result<_, MockError> {
        if address == 0x70 {
            Err(MockError::IoFailure)
        } else {
            Ok(Some(MockSmbus::new(address, Rc::clone(&state))))
        }
    })
    .err()
    .unwrap();

    assert!(matches!(error, MockError::IoFailure));
}
