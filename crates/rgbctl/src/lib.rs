//! Core library for safe, OpenRGB-derived RGB hardware discovery and control.
//!
//! [`discover`] returns one result for each detected or suspected device.
//! Inspect the list by reference and pass it intact to [`apply`] so that
//! verification failures are considered when selecting devices by [`DeviceId`].
//!
//! ```no_run
//! use rgbctl::{DeviceType, apply, discover};
//!
//! # fn main() -> Result<(), rgbctl::Error> {
//! let mut devices = discover()?;
//! for entry in &devices {
//!     match entry {
//!         Ok(handle) => println!("{:?}", handle.summary()),
//!         Err(device) => eprintln!("{}: {}", device.location, device.source),
//!     }
//! }
//! let changed = apply(&mut devices, |id| id.device_type == DeviceType::Dram, "off")?;
//! println!("Updated {} devices", changed.len());
//! # Ok(())
//! # }
//! ```
//!
//! Bus transports and protocol drivers are internal. The library never accesses
//! SPD EEPROMs, remaps device addresses, or writes lighting state to persistent
//! controller storage.

mod bus;
mod control;
mod device;
mod drivers;
mod error;

pub use control::{DeviceHandle, DeviceSummary, apply, discover};
pub use device::{DeviceId, DeviceType, UnavailableDevice, UnavailableReason};
pub use error::{DiscoveryError, Error, RetryDisposition};
