// SPDX-License-Identifier: GPL-2.0-or-later

//! Core library for safe, OpenRGB-derived RGB hardware discovery and control.
//!
//! Architecture layers:
//! - [`bus`]: shared OS transport discovery, cooperative locking, and I/O traits.
//! - [`device`]: [`Device`] trait (with per-device associated `Mode`), [`DynDevice`]
//!   type-erased handle, [`DeviceType`], and [`DeviceSelector`].
//! - `drivers`: protocol drivers and hardware detectors (e.g. ENE SMBus DRAM).
//! - [`registry`]: [`DeviceRegistry`] orchestrating discovery, preflight verification,
//!   and mode application across matching devices.

pub mod bus;
pub mod device;
mod drivers;
pub mod error;
pub mod registry;

pub use device::{
    Device, DeviceSelector, DeviceType, DynDevice, ModeInfo, ParseDeviceSelectorError,
};
pub use error::{Error, ErrorKind, RetryDisposition};
pub use registry::{DeviceRegistry, DeviceSummary};
