// SPDX-License-Identifier: GPL-2.0-or-later

//! Allowlisted hardware profiles matched against host DMI identity and logical device.

use crate::drivers::DriverSpec;
use crate::model::DeviceId;
use crate::platform::dmi::{DmiMatch, HostDmi};
use crate::platform::i2c::AdapterMatch;
use thiserror::Error;

/// One validated host-plus-device configuration permitted to touch hardware.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HardwareProfile {
    pub(crate) id: &'static str,
    pub(crate) device_id: DeviceId,
    pub(crate) dmi: DmiMatch,
    pub(crate) driver: DriverSpec,
}

#[derive(Debug, Error)]
pub(crate) enum CatalogError {
    #[error("no allowlisted profile matched device {device_id} for host DMI ({host})")]
    NoMatch { device_id: DeviceId, host: HostDmi },
    #[error("multiple allowlisted profiles matched device {device_id}: {}", matched_ids.join(", "))]
    Ambiguous {
        device_id: DeviceId,
        matched_ids: Vec<&'static str>,
    },
}

/// Explicitly allowlisted hardware profiles validated on real hardware.
pub(crate) const PROFILES: &[HardwareProfile] = &[HardwareProfile {
    id: "msi-mpg-b850-edge-ti-wifi-dram-ene",
    device_id: DeviceId::Dram,
    dmi: DmiMatch {
        board_vendor: "Micro-Star International Co., Ltd.",
        board_name: "MPG B850 EDGE TI WIFI (MS-7E62)",
        board_version: "1.0",
        product_name: "MS-7E62",
    },
    driver: DriverSpec::EneSmbus {
        adapter: AdapterMatch {
            label: "AMD FCH DIMM SMBus port",
            name: "smbus piix4 adapter port 0 at 0b00",
            pci_vendor_id: "0x1022",
            pci_device_id: "0x790b",
        },
        addresses: &[0x71, 0x73],
    },
}];

/// Selects the unique allowlisted profile matching the current host and device.
pub(crate) fn select_profile<'a>(
    profiles: &'a [HardwareProfile],
    host: &HostDmi,
    device_id: DeviceId,
) -> Result<&'a HardwareProfile, CatalogError> {
    let matched: Vec<&'a HardwareProfile> = profiles
        .iter()
        .filter(|profile| profile.device_id == device_id && profile.dmi.matches(host))
        .collect();

    match matched.as_slice() {
        [profile] => Ok(*profile),
        [] => Err(CatalogError::NoMatch {
            device_id,
            host: host.clone(),
        }),
        _ => Err(CatalogError::Ambiguous {
            device_id,
            matched_ids: matched.iter().map(|profile| profile.id).collect(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{CatalogError, HardwareProfile, PROFILES, select_profile};
    use crate::drivers::DriverSpec;
    use crate::model::DeviceId;
    use crate::platform::dmi::{DmiMatch, HostDmi};
    use crate::platform::i2c::AdapterMatch;
    use std::collections::HashSet;

    fn host_for(dmi: DmiMatch) -> HostDmi {
        HostDmi {
            board_vendor: dmi.board_vendor.to_owned(),
            board_name: dmi.board_name.to_owned(),
            board_version: dmi.board_version.to_owned(),
            product_name: dmi.product_name.to_owned(),
        }
    }

    #[test]
    fn allowlisted_profiles_enforce_unique_ids_and_safe_ene_addresses() {
        let mut seen_ids = HashSet::new();
        for profile in PROFILES {
            assert!(
                seen_ids.insert(profile.id),
                "duplicate profile id {}",
                profile.id
            );
            match profile.driver {
                DriverSpec::EneSmbus { addresses, .. } => {
                    assert!(!addresses.is_empty());
                    let mut seen_addresses = HashSet::new();
                    for &address in addresses {
                        assert!(
                            seen_addresses.insert(address),
                            "duplicate ENE address 0x{address:02X}"
                        );
                        assert!(!(0x50..=0x57).contains(&address));
                        assert_ne!(address, 0x77);
                    }
                }
            }
        }
    }

    #[test]
    fn selects_exact_matching_profile_and_rejects_unknown_hosts() {
        let profile = &PROFILES[0];
        let matched = select_profile(PROFILES, &host_for(profile.dmi), DeviceId::Dram).unwrap();
        assert_eq!(matched.id, profile.id);

        let mut other_host = host_for(profile.dmi);
        other_host.board_name = "Other Board".to_owned();
        let error = select_profile(PROFILES, &other_host, DeviceId::Dram).unwrap_err();
        assert!(matches!(error, CatalogError::NoMatch { .. }));
    }

    #[test]
    fn rejects_ambiguous_matching_profiles() {
        let dmi = DmiMatch {
            board_vendor: "vendor",
            board_name: "board",
            board_version: "1.0",
            product_name: "product",
        };
        let driver = DriverSpec::EneSmbus {
            adapter: AdapterMatch {
                label: "adapter",
                name: "smbus",
                pci_vendor_id: "0x1022",
                pci_device_id: "0x790b",
            },
            addresses: &[0x71],
        };
        let duplicates = [
            HardwareProfile {
                id: "profile-a",
                device_id: DeviceId::Dram,
                dmi,
                driver,
            },
            HardwareProfile {
                id: "profile-b",
                device_id: DeviceId::Dram,
                dmi,
                driver,
            },
        ];

        let error = select_profile(&duplicates, &host_for(dmi), DeviceId::Dram).unwrap_err();
        assert!(matches!(
            error,
            CatalogError::Ambiguous { ref matched_ids, .. }
                if matched_ids == &["profile-a", "profile-b"]
        ));
    }
}
