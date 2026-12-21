//! Device discovery and coordinated mode application.

use crate::{
    bus::smbus::SmbusAdapter,
    device::{Device, DeviceId, DynDevice, UnavailableDevice, UnavailableReason},
    drivers::ene::EneDramDevice,
    error::{DiscoveryError, Error},
};

/// Immutable metadata snapshot for one verified RGB device.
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

/// A verified device and the resources needed to control it.
///
/// Each handle keeps its bus locked against other `rgbctl` processes until the
/// last handle on that bus is dropped. Keep a copy of the [summary](Self::summary)
/// instead of the handle when only metadata is needed.
pub struct DeviceHandle {
    summary: DeviceSummary,
    device: Box<dyn DynDevice>,
}

impl DeviceHandle {
    fn new(device: impl Device + 'static) -> Self {
        Self {
            summary: DeviceSummary {
                id: DeviceId {
                    device_type: device.device_type(),
                    suffix: device.id_suffix(),
                },
                name: device.name().to_owned(),
                location: device.location().to_owned(),
                supported_modes: device.supported_modes(),
            },
            device: Box::new(device),
        }
    }

    /// Returns the hardware identity used for selection by [`apply`].
    pub fn id(&self) -> &DeviceId {
        &self.summary.id
    }

    /// Returns the metadata captured during discovery without accessing hardware.
    pub fn summary(&self) -> &DeviceSummary {
        &self.summary
    }
}

/// Discovers RGB devices in probe order, with one result per detected or suspected device.
///
/// Each entry contains a verified [`DeviceHandle`] or an [`UnavailableDevice`]
/// describing incompatible firmware or a failed transfer. Pass the full list to
/// [`apply`] so it can check all matching entries before changing the lighting.
///
/// This blocks while probing hardware. A matching read-only signature permits
/// register-select writes to check firmware, which do not change lighting.
/// An address that does not answer its first read is treated as empty. This is
/// best effort because Intel SMBus controllers report some timeouts the same way.
///
/// Each bus is locked before probing. This excludes only other `rgbctl`
/// processes, not OpenRGB, vendor software, or kernel drivers.
///
/// # Errors
///
/// Returns [`DiscoveryError`] when no supported bus exists or a bus cannot be
/// inspected, locked, or opened. No partial list is returned in that case.
pub fn discover() -> Result<Vec<Result<DeviceHandle, UnavailableDevice>>, DiscoveryError> {
    let buses = SmbusAdapter::discover_dimm_buses()?;
    let mut devices = Vec::new();
    for bus in &buses {
        devices.extend(into_handles(EneDramDevice::detect(bus)?));
    }
    Ok(devices)
}

/// Erase the driver type while keeping failures in their original positions.
fn into_handles<D: Device + 'static>(
    candidates: Vec<Result<D, UnavailableDevice>>,
) -> impl Iterator<Item = Result<DeviceHandle, UnavailableDevice>> {
    candidates
        .into_iter()
        .map(|candidate| candidate.map(DeviceHandle::new))
}

/// Applies `mode` to every device in the supplied slice whose identity satisfies `matches`.
///
/// Pass the entire list from [`discover`] and select by ID. Removing failed
/// entries before calling this function excludes them from preflight checks.
/// If nothing matches, returns an empty list without validating the mode.
/// Otherwise, validates all selected devices before the first lighting write
/// and returns summaries in slice order.
///
/// # Errors
///
/// A matching [`UnavailableReason::Unverified`] entry causes [`Error::Unavailable`]
/// before any lighting changes. Matching [`UnavailableReason::Incompatible`]
/// entries are skipped if a verified device matches. If only incompatible
/// devices match, the first one causes [`Error::Unavailable`].
///
/// Returns [`Error::UnsupportedMode`] before changing any lighting when a
/// selected device rejects `mode`.
///
/// Returns [`Error::Apply`] on the first write failure, with the number of
/// devices completed before it. Earlier devices remain changed, and the
/// failing device may have received part of its register sequence.
pub fn apply(
    devices: &mut [Result<DeviceHandle, UnavailableDevice>],
    matches: impl Fn(&DeviceId) -> bool,
    mode: &str,
) -> Result<Vec<DeviceSummary>, Error> {
    let mut selected = Vec::new();
    let mut incompatible = None;
    for entry in devices {
        match entry {
            Ok(device) if matches(device.id()) => selected.push(device),
            Err(device) if matches(&device.id) => match device.reason {
                UnavailableReason::Unverified => return Err(Error::unavailable(device)),
                UnavailableReason::Incompatible => {
                    incompatible.get_or_insert(device);
                }
            },
            _ => {}
        }
    }

    if selected.is_empty() {
        if let Some(device) = incompatible {
            return Err(Error::unavailable(device));
        }
    }

    for handle in &selected {
        handle
            .device
            .validate_mode(mode)
            .map_err(|source| Error::UnsupportedMode {
                id: handle.id().clone(),
                source,
            })?;
    }

    let total_devices = selected.len();
    let mut applied = Vec::with_capacity(total_devices);
    for (completed_devices, handle) in selected.into_iter().enumerate() {
        handle
            .device
            .apply_mode_str(mode)
            .map_err(|source| Error::Apply {
                id: handle.id().clone(),
                completed_devices,
                total_devices,
                source,
            })?;
        applied.push(handle.summary().clone());
    }

    Ok(applied)
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
