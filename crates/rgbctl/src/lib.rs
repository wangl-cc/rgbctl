//! Core library for safe, OpenRGB-derived RGB hardware discovery and control.
//!
//! [`DeviceRegistry::discover`] finds and verifies supported devices,
//! [`DeviceRegistry::summaries`] describes them, and [`DeviceRegistry::apply`]
//! changes the ones that the caller selects by [`DeviceId`].
//!
//! Bus transports and protocol drivers are internal. The library never accesses
//! SPD EEPROMs, remaps device addresses, or writes lighting state to persistent
//! controller storage.

mod bus;
mod device;
mod drivers;
mod error;
mod registry;

pub use device::{DeviceId, DeviceType, UnavailableDevice, UnavailableReason};
pub use error::{DiscoveryError, Error, RetryDisposition};
pub use registry::{DeviceRegistry, DeviceSummary};
