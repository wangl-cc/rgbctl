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

/// Base SMBus address for ENE DRAM controllers; `address - ENE_BASE_ADDRESS`
/// yields the stable physical DIMM slot index (`0x70` -> `0`, `0x71` -> `1`, etc.).
const ENE_BASE_ADDRESS: u16 = 0x70;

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

    fn id_suffix(&self) -> String {
        (self.address - ENE_BASE_ADDRESS).to_string()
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
#[path = "ene_tests.rs"]
mod tests;
