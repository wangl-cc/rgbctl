//! Device discovery and coordinated mode application to caller-selected devices.

use std::sync::Arc;

use crate::{
    bus::smbus::SmbusBus,
    device::{DeviceId, DynDevice, UnavailableDevice, UnavailableReason},
    drivers::ene::EneDramDevice,
    error::Error,
};

/// Immutable metadata snapshot for one discovered and verified RGB device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceSummary {
    /// Hardware identity of the device.
    pub id: DeviceId,
    /// Human-readable device name.
    pub name: String,
    /// Transport location string.
    pub location: String,
    /// Canonical mode names supported by this device.
    pub supported_modes: &'static [&'static str],
}

impl DeviceSummary {
    fn from_device(device: &dyn DynDevice) -> Self {
        Self {
            id: device.id(),
            name: device.name().to_owned(),
            location: device.location().to_owned(),
            supported_modes: device.supported_modes(),
        }
    }
}

/// Snapshot of the hardware devices found by one discovery.
///
/// Devices added or removed later are not reflected. While the registry holds a
/// verified device, it also holds the exclusive lock on that device's bus, so
/// discovery in any other `rgbctl` process fails with a retryable error.
/// Long-running callers should drop the registry between operations.
pub struct DeviceRegistry {
    devices: Vec<Box<dyn DynDevice>>,
    unavailable: Vec<UnavailableDevice>,
}

impl DeviceRegistry {
    /// Discovers and verifies all supported RGB devices across safe system buses.
    ///
    /// This accesses hardware and blocks until every candidate address has been
    /// probed. Probing does not change lighting, but after a device matches its
    /// read-only signature, checking its firmware requires register-select writes.
    ///
    /// Each bus is locked before it is probed. The lock excludes only other
    /// `rgbctl` processes. It does not stop OpenRGB, vendor software, or kernel
    /// drivers from using the same bus.
    ///
    /// Incompatible firmware or a failed transfer at one address does not fail
    /// discovery. [`Self::unavailable`] reports the affected device instead.
    ///
    /// An address that does not answer its first read is treated as empty. This is
    /// best effort: Intel SMBus controllers report some communication timeouts the
    /// same way, so a device that times out at that moment is missed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Discovery`] when no supported bus exists, or when a bus
    /// cannot be inspected, locked, or opened.
    pub fn discover() -> Result<Self, Error> {
        let buses = SmbusBus::discover_dimm_buses()?;

        let mut registry = Self {
            devices: Vec::new(),
            unavailable: Vec::new(),
        };
        for bus in &buses {
            registry.add_candidates(EneDramDevice::detect(bus)?);
        }
        Ok(registry)
    }

    fn add_candidates<D: DynDevice + 'static>(
        &mut self,
        candidates: Vec<Result<D, UnavailableDevice>>,
    ) {
        for candidate in candidates {
            match candidate {
                Ok(device) => self.devices.push(Box::new(device)),
                Err(device) => self.unavailable.push(device),
            }
        }
    }

    /// Returns metadata summaries for every verified device in discovery order.
    pub fn summaries(&self) -> Vec<DeviceSummary> {
        self.devices
            .iter()
            .map(|device| DeviceSummary::from_device(device.as_ref()))
            .collect()
    }

    /// Returns the detected or suspected devices that cannot be controlled, in
    /// discovery order.
    pub fn unavailable(&self) -> &[UnavailableDevice] {
        &self.unavailable
    }

    /// Applies `mode` to every device whose identity satisfies `matches`.
    ///
    /// Validates mode support across all matching devices before changing their
    /// lighting, then applies the mode and returns summaries in discovery order.
    /// When no device matches, this returns an empty result without validating
    /// the mode, so callers that require a match must check for it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] before changing any lighting when a matching
    /// device is [`UnavailableReason::Unverified`], because skipping it could
    /// silently leave part of the selection unchanged. A matching device that is
    /// [`UnavailableReason::Incompatible`] is skipped when a verified device
    /// matches, and causes the same error when no matching device is verified or
    /// unverified.
    ///
    /// Returns [`Error::UnsupportedMode`] before changing any lighting when a
    /// matching device rejects `mode`.
    ///
    /// Returns [`Error::Apply`] on the first write failure, with the number of
    /// devices completed before it. Earlier devices remain changed, and the
    /// failing device may have received part of its register sequence.
    pub fn apply(
        &mut self,
        matches: impl Fn(&DeviceId) -> bool,
        mode: &str,
    ) -> Result<Vec<DeviceSummary>, Error> {
        let mut devices: Vec<_> = self
            .devices
            .iter_mut()
            .filter(|device| matches(&device.id()))
            .collect();

        let blocking = self
            .unavailable
            .iter()
            .filter(|device| matches(&device.id))
            .filter(|device| match device.reason {
                UnavailableReason::Unverified => true,
                UnavailableReason::Incompatible => devices.is_empty(),
            })
            // A failed verification is the more actionable cause, so report it first.
            .min_by_key(|device| device.reason == UnavailableReason::Incompatible);
        if let Some(device) = blocking {
            return Err(Error::Unavailable {
                id: device.id.clone(),
                source: Arc::clone(&device.source),
            });
        }

        for device in &devices {
            device
                .validate_mode(mode)
                .map_err(|source| Error::UnsupportedMode {
                    id: device.id(),
                    source,
                })?;
        }

        let total_devices = devices.len();
        let mut applied = Vec::with_capacity(total_devices);
        for (completed_devices, device) in devices.iter_mut().enumerate() {
            device.apply_mode_str(mode).map_err(|source| Error::Apply {
                id: device.id(),
                completed_devices,
                total_devices,
                source,
            })?;
            applied.push(DeviceSummary::from_device(device.as_ref()));
        }

        Ok(applied)
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
