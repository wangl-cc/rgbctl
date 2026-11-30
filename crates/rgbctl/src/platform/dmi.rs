// SPDX-License-Identifier: GPL-2.0-or-later

//! Linux DMI host identity reading and exact allowlist matching.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub(crate) const DMI_ID_ROOT: &str = "/sys/class/dmi/id";

#[derive(Debug, Error)]
pub(crate) enum DmiError {
    #[error("cannot read DMI field {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Exact DMI fields required to match a host allowlist profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DmiMatch {
    pub(crate) board_vendor: &'static str,
    pub(crate) board_name: &'static str,
    pub(crate) board_version: &'static str,
    pub(crate) product_name: &'static str,
}

impl DmiMatch {
    pub(crate) fn matches(&self, host: &HostDmi) -> bool {
        host.board_vendor == self.board_vendor
            && host.board_name == self.board_name
            && host.board_version == self.board_version
            && host.product_name == self.product_name
    }
}

/// Host DMI identity read once from sysfs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HostDmi {
    pub(crate) board_vendor: String,
    pub(crate) board_name: String,
    pub(crate) board_version: String,
    pub(crate) product_name: String,
}

impl HostDmi {
    pub(crate) fn read(dmi_root: &Path) -> Result<Self, DmiError> {
        Ok(Self {
            board_vendor: read_field(dmi_root, "board_vendor")?,
            board_name: read_field(dmi_root, "board_name")?,
            board_version: read_field(dmi_root, "board_version")?,
            product_name: read_field(dmi_root, "product_name")?,
        })
    }
}

impl fmt::Display for HostDmi {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "board_vendor={:?}, board_name={:?}, board_version={:?}, product_name={:?}",
            self.board_vendor, self.board_name, self.board_version, self.product_name
        )
    }
}

fn read_field(dmi_root: &Path, field: &str) -> Result<String, DmiError> {
    let path = dmi_root.join(field);
    let value = fs::read_to_string(&path).map_err(|source| DmiError::Read {
        path: path.clone(),
        source,
    })?;
    Ok(value.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::{DmiError, DmiMatch, HostDmi};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rgbctl-dmi-{}-{}-{name}",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn sample_match() -> DmiMatch {
        DmiMatch {
            board_vendor: "vendor",
            board_name: "board",
            board_version: "version",
            product_name: "product",
        }
    }

    fn write_dmi(root: &Path) {
        fs::create_dir(root).unwrap();
        for (field, value) in [
            ("board_vendor", "vendor"),
            ("board_name", "board"),
            ("board_version", "version"),
            ("product_name", "product"),
        ] {
            fs::write(root.join(field), format!("{value}\n")).unwrap();
        }
    }

    #[test]
    fn reads_and_requires_every_exact_dmi_field() {
        let root = temp_dir("exact");
        write_dmi(&root);

        let host = HostDmi::read(&root).unwrap();
        assert!(sample_match().matches(&host));

        fs::write(root.join("board_name"), "another-board\n").unwrap();
        let mismatched = HostDmi::read(&root).unwrap();
        assert!(!sample_match().matches(&mismatched));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reports_missing_dmi_field_as_read_error() {
        let root = temp_dir("missing");
        fs::create_dir(&root).unwrap();

        let error = HostDmi::read(&root).unwrap_err();
        assert!(matches!(error, DmiError::Read { .. }));

        fs::remove_dir_all(root).unwrap();
    }
}
