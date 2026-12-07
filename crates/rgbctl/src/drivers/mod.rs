// SPDX-License-Identifier: GPL-2.0-or-later

//! Protocol drivers and OpenRGB-style hardware detectors.
//!
//! Each protocol submodule implements one or more [`crate::device::Device`]
//! types (each owning its own `Mode` type) and a detector function that probes
//! safe buses and returns discovered device instances.

pub(crate) mod ene;
