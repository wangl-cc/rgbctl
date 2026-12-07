//! ENE SMBus DRAM RGB detector and per-DIMM device driver.
//!
//! Derived from OpenRGB's `ENESMBusController` and `DetectENESMBusControllers`
//! (commit `7b1817a0b8f4c775872da178d431266484a4d582`).
//!
//! Detection and safety invariants enforced by this driver:
//! - Never probes SPD EEPROM addresses (`0x50..=0x57`) or ENE remapping (`0x77`).
//! - Never writes persistent controller save registers (`0x80F8`, `0x80F9`).
//! - During detection, every candidate address must pass the 16-byte ENE
//!   signature (`0xA0..=0xAF`) and must not carry the NUL-terminated `"Micron\0"`
//!   incompatible firmware marker at `0x1030` before an [`EneDramDevice`] is
//!   constructed.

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

/// One verified physical ENE SMBus DRAM controller at a single 7-bit SMBus address.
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

    fn apply_mode(&mut self, mode: Self::Mode) -> Result<(), BoxError> {
        self.write_mode(mode).map_err(BoxError::from)
    }
}

fn is_compatible_ene_target<T: SmbusIo>(target: &mut T) -> bool {
    for offset in 0..ENE_SIGNATURE_LEN {
        match target.read_byte_data(ENE_SIGNATURE_START + offset) {
            Ok(actual) if actual == offset => {}
            Ok(_) | Err(_) => return false,
        }
    }

    for (offset, &expected) in MICRON_FIRMWARE_MARKER.iter().enumerate() {
        let register = ENE_REGISTER_MICRON_CHECK + offset as u16;
        if target
            .write_word_data(ENE_COMMAND_REGISTER, register.swap_bytes())
            .is_err()
        {
            return false;
        }
        match target.read_byte_data(ENE_COMMAND_READ) {
            Ok(actual) if actual == expected => {}
            Ok(_) => return true,
            Err(_) => return false,
        }
    }

    // Full NUL-terminated "Micron\0" marker matched: reject this incompatible firmware.
    false
}

/// Probes candidate ENE addresses on one locked DIMM SMBus and returns one
/// verified [`EneDramDevice`] per compatible DIMM slot.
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
        if is_compatible_ene_target(&mut target) {
            devices.push(Box::new(EneDramDevice::new(address, location, target)));
        }
    }

    Ok(devices)
}

#[cfg(test)]
#[path = "ene_tests.rs"]
mod tests;
