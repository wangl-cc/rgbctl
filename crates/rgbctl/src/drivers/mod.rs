// SPDX-License-Identifier: GPL-2.0-or-later

//! Hardware protocol driver abstraction and driver selection.
//!
//! Each supported RGB protocol lives in its own submodule under `drivers/` and
//! implements [`Driver`]. Adding a new OpenRGB-derived controller requires
//! adding a driver submodule, a [`DriverSpec`] variant, and one or more
//! allowlisted profiles in [`crate::catalog`].

pub(crate) mod ene;

use crate::error::{BoxError, Error, ErrorKind, RetryDisposition};
use crate::model::{DeviceId, Mode};
use crate::platform::i2c::{self, AdapterMatch};
use ene::EneDriver;
use std::path::Path;

/// Uniform interface implemented by every hardware protocol driver.
pub(crate) trait Driver {
    /// Returns the OS device node path opened by this driver (for example `/dev/i2c-1`).
    fn transport_path(&self) -> &Path;

    /// Returns a human-readable description of the fixed hardware targets.
    fn target_label(&self) -> String;

    /// Returns the lighting modes supported by this driver.
    fn supported_modes(&self) -> &'static [Mode];

    /// Verifies target compatibility without intentionally changing lighting state.
    fn verify(&mut self) -> Result<(), BoxError>;

    /// Verifies target compatibility and applies the requested lighting mode.
    fn apply(&mut self, mode: Mode) -> Result<(), BoxError>;
}

/// Static configuration describing how to open a driver for an allowlisted profile.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DriverSpec {
    /// Fixed-address ENE DRAM RGB controllers accessed over a matched Linux SMBus adapter.
    EneSmbus {
        adapter: AdapterMatch,
        addresses: &'static [u16],
    },
}

impl DriverSpec {
    /// Discovers transport resources, acquires any required bus lock, and opens the driver.
    pub(crate) fn open(&self, device_id: DeviceId) -> Result<Box<dyn Driver>, Error> {
        match self {
            Self::EneSmbus { adapter, addresses } => {
                let path = i2c::find_i2c_adapter(
                    Path::new(i2c::SYSFS_I2C_DEVICES),
                    Path::new(i2c::DEV_ROOT),
                    adapter,
                )
                .map_err(|source| {
                    Error::new(
                        device_id,
                        ErrorKind::Platform,
                        source.retry_disposition(),
                        source,
                    )
                })?;
                let bus_lock = i2c::BusLock::acquire(&path).map_err(|source| {
                    Error::new(
                        device_id,
                        ErrorKind::Platform,
                        source.retry_disposition(),
                        source,
                    )
                })?;
                let driver = EneDriver::open(path, addresses, bus_lock).map_err(|source| {
                    Error::new(
                        device_id,
                        ErrorKind::DriverOpen,
                        RetryDisposition::Never,
                        source,
                    )
                })?;
                Ok(Box::new(driver))
            }
        }
    }
}
