// SPDX-License-Identifier: GPL-2.0-or-later

//! Hardware-access building blocks for controlling allowlisted RGB devices.
//!
//! The library owns device identifiers, desired states, hardware matching,
//! and controller access. Command-line parsing and process-level error
//! reporting belong to the `rgbctl` binary.

#![forbid(unsafe_code)]

mod domain;
mod hardware;

pub use domain::{
    DeviceId, DeviceState, ParseDeviceIdError, ParseDeviceStateError, ParseStateError, State,
};
pub use hardware::{ApplyProgress, DeviceController, Error, ErrorKind, RetryDisposition};
