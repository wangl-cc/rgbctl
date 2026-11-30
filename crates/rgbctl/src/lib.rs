// SPDX-License-Identifier: GPL-2.0-or-later

//! Core library for allowlisted RGB hardware control.
//!
//! This crate owns logical device and mode models, host/platform verification,
//! hardware allowlist profiles, and protocol drivers. Command-line parsing,
//! `systemd` template instance syntax, and process exit codes belong to the
//! `rgbctl-cli` binary crate.

mod catalog;
mod controller;
mod drivers;
mod error;
mod model;
mod platform;

pub use controller::DeviceController;
pub use error::{Error, ErrorKind, RetryDisposition};
pub use model::{DeviceId, Mode, ParseDeviceIdError, ParseModeError};
