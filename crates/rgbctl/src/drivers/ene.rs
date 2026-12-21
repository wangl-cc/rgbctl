//! ENE SMBus DRAM RGB detector and per-DIMM device driver.
//!
//! Derived from OpenRGB's `ENESMBusController` and `DetectENESMBusControllers`
//! (commit `7b1817a0b8f4c775872da178d431266484a4d582`).
//!
//! Detection and safety boundaries:
//! - Never probes SPD EEPROM addresses (`0x50..=0x57`) or performs ENE `0x77` address remapping.
//! - Never writes persistent controller save registers (`0x80F8`, `0x80F9`).
//! - Performs pure read-only verification of the 16-byte ENE signature (`0xA0..=0xAF`) before
//!   issuing the indirect register-select write (`0x00`) needed to read the `"Micron\0"` firmware
//!   exclusion marker at `0x1030`.
//! - Ignores empty addresses and foreign devices, but reports incompatible firmware and failed
//!   transfers, so that an incomplete result is visible. A first read without a response counts as
//!   an empty address, which is best effort because a timeout can look the same.

use std::{fmt, str::FromStr, sync::Arc};

use thiserror::Error;

use crate::{
    bus::smbus::{LinuxSmbusTarget, SmbusAdapter, SmbusError, SmbusIo},
    device::{Device, DeviceId, DeviceType, UnavailableDevice, UnavailableReason},
    error::BoxError,
};

/// Base SMBus address for ENE DRAM controllers; `address - ENE_BASE_ADDRESS`
/// yields the stable physical DIMM slot index (`0x70` -> `0`, `0x71` -> `1`, etc.).
///
/// `/dev/i2c-N` bus indices are intentionally omitted: Linux bus numbers are not
/// stable across boots, and RGB-DRAM-capable desktop/workstation platforms expose
/// a single DIMM SMBus controller.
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

const SUPPORTED_MODES: &[&str] = &["off", "rainbow"];

#[derive(Debug, Error)]
pub(crate) enum EneError {
    #[error("signature read failed at 0x{address:02X}, register 0x{register:02X}")]
    SignatureRead {
        address: u16,
        register: u8,
        #[source]
        source: BoxError,
    },
    #[error("firmware register-select failed at 0x{address:02X}, register 0x{register:04X}")]
    FirmwareSelect {
        address: u16,
        register: u16,
        #[source]
        source: BoxError,
    },
    #[error("firmware read failed at 0x{address:02X}, register 0x{register:04X}")]
    FirmwareRead {
        address: u16,
        register: u16,
        #[source]
        source: BoxError,
    },
    #[error("known-incompatible Micron ENE firmware at 0x{address:02X}")]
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

impl EneError {
    fn unavailable_reason(&self) -> UnavailableReason {
        match self {
            Self::IncompatibleMicronFirmware { .. } => UnavailableReason::Incompatible,
            _ => UnavailableReason::Unverified,
        }
    }
}

fn id_suffix(address: u16) -> String {
    (address - ENE_BASE_ADDRESS).to_string()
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
        id_suffix(self.address)
    }

    fn name(&self) -> &str {
        "ENE DRAM SMBus Controller"
    }

    fn location(&self) -> &str {
        &self.location
    }

    fn supported_modes(&self) -> &'static [&'static str] {
        SUPPORTED_MODES
    }

    fn apply_mode(&mut self, mode: Self::Mode) -> Result<(), BoxError> {
        self.write_mode(mode).map_err(BoxError::from)
    }
}

impl EneDramDevice<LinuxSmbusTarget> {
    /// Probes candidate ENE addresses on one locked DIMM SMBus and returns one
    /// verified [`EneDramDevice`] per compatible DIMM slot, or an
    /// [`UnavailableDevice`] when the slot is incompatible or cannot be verified.
    pub(crate) fn detect(
        bus: &SmbusAdapter,
    ) -> Result<Vec<Result<Self, UnavailableDevice>>, SmbusError> {
        let bus_label = bus.path().display().to_string();
        Self::detect_in(&bus_label, |address| bus.try_open_target(address))
    }
}

impl<T: SmbusIo> EneDramDevice<T> {
    fn detect_in<E>(
        bus_label: &str,
        mut open: impl FnMut(u16) -> Result<Option<T>, E>,
    ) -> Result<Vec<Result<Self, UnavailableDevice>>, E> {
        let mut candidates = Vec::new();
        for &address in CANDIDATE_ADDRESSES {
            let Some(mut target) = open(address)? else {
                continue;
            };
            let location = format!("{bus_label} @ 0x{address:02X}");
            match is_compatible(address, &mut target) {
                Ok(true) => candidates.push(Ok(Self::new(address, location, target))),
                Ok(false) => {}
                Err(error) => candidates.push(Err(UnavailableDevice {
                    id: DeviceId {
                        device_type: DeviceType::Dram,
                        suffix: id_suffix(address),
                    },
                    location,
                    reason: error.unavailable_reason(),
                    source: Arc::new(error),
                })),
            }
        }
        Ok(candidates)
    }
}

/// Returns whether `target` is an ENE controller that this driver can use.
///
/// `Ok(false)` means that the address appears empty or belongs to a foreign device.
/// An error means that the device is incompatible, or that a failed transfer
/// prevented its identification.
fn is_compatible<T: SmbusIo>(address: u16, target: &mut T) -> Result<bool, EneError> {
    if !has_ene_signature(address, target)? {
        return Ok(false);
    }
    reject_micron_firmware(address, target)?;
    Ok(true)
}

fn has_ene_signature<T: SmbusIo>(address: u16, target: &mut T) -> Result<bool, EneError> {
    for offset in 0..ENE_SIGNATURE_LEN {
        let register = ENE_SIGNATURE_START + offset;
        match target.read_byte_data(register) {
            Ok(actual) if actual == offset => {}
            Ok(_) => return Ok(false),
            // Treat a missing response as an empty address until the device has answered once.
            // Treating it as a failure instead would reject every system with an empty slot.
            Err(source) if offset == 0 && T::is_no_response(&source) => return Ok(false),
            Err(source) => {
                return Err(EneError::SignatureRead {
                    address,
                    register,
                    source: Box::new(source),
                });
            }
        }
    }
    Ok(true)
}

fn reject_micron_firmware<T: SmbusIo>(address: u16, target: &mut T) -> Result<(), EneError> {
    for (offset, &expected) in MICRON_FIRMWARE_MARKER.iter().enumerate() {
        let register = ENE_REGISTER_MICRON_CHECK + offset as u16;
        target
            .write_word_data(ENE_COMMAND_REGISTER, register.swap_bytes())
            .map_err(|source| EneError::FirmwareSelect {
                address,
                register,
                source: Box::new(source),
            })?;
        let actual =
            target
                .read_byte_data(ENE_COMMAND_READ)
                .map_err(|source| EneError::FirmwareRead {
                    address,
                    register,
                    source: Box::new(source),
                })?;
        if actual != expected {
            return Ok(());
        }
    }

    // The full NUL-terminated "Micron\0" marker matched.
    Err(EneError::IncompatibleMicronFirmware { address })
}

#[cfg(test)]
#[path = "ene_tests.rs"]
mod tests;
