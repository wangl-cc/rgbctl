// SPDX-License-Identifier: GPL-2.0-or-later

//! Fixed-target driver for allowlisted ENE DRAM RGB controllers.
//!
//! Protocol and compatibility checks are derived from OpenRGB's
//! `ENESMBusController` implementation (commit `7b1817a0b8f4c775872da178d431266484a4d582`).
//!
//! Safety invariants enforced by this driver:
//! - No I2C bus scanning or forced-address probing; only allowlisted addresses are opened.
//! - No SPD EEPROM access (`0x50..=0x57`) and no ENE address remapping (`0x77`).
//! - No persistent controller save writes (`0x80F8`, `0x80F9`).
//! - All targets must pass the 16-byte ENE signature check and the NUL-terminated
//!   `"Micron\0"` incompatibility check before any lighting-state register write occurs.
//!   Firmware readback selects an internal ENE register via command `0x00`, but never
//!   writes the command-value register `0x01`.

use crate::drivers::Driver;
use crate::error::BoxError;
use crate::model::Mode;
use crate::platform::i2c::BusLock;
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
// Preserve the terminating NUL to match OpenRGB's strcmp(identifier, "Micron")
// compatibility check rather than rejecting identifiers that only share a prefix.
const MICRON_FIRMWARE_MARKER: &[u8] = b"Micron\0";

const ENE_REGISTER_DIRECT: u16 = 0x8020;
const ENE_REGISTER_MODE: u16 = 0x8021;
const ENE_REGISTER_SPEED: u16 = 0x8022;
const ENE_REGISTER_DIRECTION: u16 = 0x8023;
const ENE_REGISTER_APPLY: u16 = 0x80A0;

const SUPPORTED_MODES: &[Mode] = &[Mode::Off, Mode::Rainbow];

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
pub(super) enum EneApplyError {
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

pub(super) struct EneDriver<D = LinuxI2CDevice, L = BusLock> {
    path: PathBuf,
    controllers: Vec<EneController<D>>,
    _bus_lock: L,
}

impl<D, L> EneDriver<D, L> {
    fn writes_for_mode(mode: Mode) -> &'static [(u16, u8)] {
        match mode {
            Mode::Off => &OFF_WRITES,
            Mode::Rainbow => &RAINBOW_WRITES,
        }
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

impl EneDriver<LinuxI2CDevice, BusLock> {
    pub(super) fn open(
        path: PathBuf,
        addresses: &[u16],
        bus_lock: BusLock,
    ) -> Result<Self, EneError> {
        let controllers = addresses
            .iter()
            .copied()
            .map(|address| EneController::open(&path, address))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            path,
            controllers,
            _bus_lock: bus_lock,
        })
    }
}

impl<D: SmbusIo, L> EneDriver<D, L> {
    fn verify_targets(&mut self) -> Result<(), EneError> {
        for controller in &mut self.controllers {
            controller.verify_signature()?;
        }
        for controller in &mut self.controllers {
            controller.reject_incompatible_firmware()?;
        }
        Ok(())
    }

    fn apply_mode(&mut self, mode: Mode) -> Result<(), EneApplyError> {
        let writes = Self::writes_for_mode(mode);
        self.verify_targets()
            .map_err(|source| EneApplyError::Preflight { source })?;

        let total_targets = self.controllers.len();
        for (controller_index, controller) in self.controllers.iter_mut().enumerate() {
            for (write_index, &(register, value)) in writes.iter().enumerate() {
                controller
                    .write_register(register, value)
                    .map_err(|source| EneApplyError::Write {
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

impl<D: SmbusIo, L> Driver for EneDriver<D, L> {
    fn transport_path(&self) -> &Path {
        &self.path
    }

    fn target_label(&self) -> String {
        Self::format_target_label(
            &self
                .controllers
                .iter()
                .map(|controller| controller.address)
                .collect::<Vec<_>>(),
        )
    }

    fn supported_modes(&self) -> &'static [Mode] {
        SUPPORTED_MODES
    }

    fn verify(&mut self) -> Result<(), BoxError> {
        self.verify_targets().map_err(BoxError::from)
    }

    fn apply(&mut self, mode: Mode) -> Result<(), BoxError> {
        self.apply_mode(mode).map_err(BoxError::from)
    }
}

#[cfg(test)]
mod tests;
