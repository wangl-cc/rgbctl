// SPDX-License-Identifier: GPL-2.0-or-later

//! Exact allowlist for the hardware combination exercised on this machine.

use super::platform::{AdapterMatch, DmiMatch};
use crate::domain::DeviceId;

pub(super) struct HardwareProfile {
    pub(super) device_id: DeviceId,
    pub(super) dmi: DmiMatch,
    pub(super) adapter: AdapterMatch,
    pub(super) ene_addresses: [u16; 2],
}

pub(super) const CURRENT_PROFILE: HardwareProfile = HardwareProfile {
    device_id: DeviceId::Dram,
    dmi: DmiMatch {
        board_vendor: "Micro-Star International Co., Ltd.",
        board_name: "MPG B850 EDGE TI WIFI (MS-7E62)",
        board_version: "1.0",
        product_name: "MS-7E62",
    },
    adapter: AdapterMatch {
        label: "AMD FCH DIMM SMBus port",
        name: "smbus piix4 adapter port 0 at 0b00",
        pci_vendor_id: "0x1022",
        pci_device_id: "0x790b",
    },
    ene_addresses: [0x71, 0x73],
};

#[cfg(test)]
mod tests {
    use super::CURRENT_PROFILE;

    #[test]
    fn targets_exclude_spd_and_remapping_addresses() {
        for address in CURRENT_PROFILE.ene_addresses {
            assert!(!(0x50..=0x57).contains(&address));
            assert_ne!(address, 0x77);
        }
    }

    #[test]
    fn logical_device_id_is_stable() {
        assert_eq!(CURRENT_PROFILE.device_id.to_string(), "dram");
    }
}
