// SPDX-License-Identifier: GPL-2.0-or-later

use clap::{CommandFactory, Parser, Subcommand};
use rgbctl::{DeviceId, Mode, ParseDeviceIdError, ParseModeError};
use std::error::Error as StdError;
use std::fmt;
use std::io::{self, Write};
use std::str::FromStr;

#[derive(Debug, Parser)]
#[command(
    name = "rgbctl",
    version,
    about = "Control allowlisted RGB devices on Linux",
    disable_help_subcommand = true
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Subcommand)]
pub(crate) enum Command {
    /// Match and verify a device without applying a lighting mode.
    Probe {
        #[arg(value_name = "DEVICE")]
        device: DeviceId,
    },
    /// Apply a lighting mode to a device.
    Set {
        #[arg(value_name = "DEVICE")]
        device: DeviceId,
        #[arg(value_name = "MODE")]
        mode: Mode,
    },
    /// Apply a systemd template instance (`DEVICE:MODE`).
    Apply {
        #[arg(value_name = "DEVICE:MODE")]
        target: DeviceMode,
    },
}

/// Parsed `DEVICE:MODE` value used by `rgbctl apply` and `rgbctl@.service`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DeviceMode {
    device: DeviceId,
    mode: Mode,
}

impl DeviceMode {
    pub(crate) const fn new(device: DeviceId, mode: Mode) -> Self {
        Self { device, mode }
    }

    pub(crate) const fn device(self) -> DeviceId {
        self.device
    }

    pub(crate) const fn mode(self) -> Mode {
        self.mode
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ParseDeviceModeError {
    Format,
    Device(ParseDeviceIdError),
    Mode(ParseModeError),
}

impl fmt::Display for ParseDeviceModeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format => formatter.write_str("expected DEVICE:MODE, for example dram:off"),
            Self::Device(error) => error.fmt(formatter),
            Self::Mode(error) => error.fmt(formatter),
        }
    }
}

impl StdError for ParseDeviceModeError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Format => None,
            Self::Device(error) => Some(error),
            Self::Mode(error) => Some(error),
        }
    }
}

impl FromStr for DeviceMode {
    type Err = ParseDeviceModeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some((device, mode)) = value.split_once(':') else {
            return Err(ParseDeviceModeError::Format);
        };
        if device.is_empty() || mode.is_empty() || mode.contains(':') {
            return Err(ParseDeviceModeError::Format);
        }
        Ok(Self::new(
            device.parse().map_err(ParseDeviceModeError::Device)?,
            mode.parse().map_err(ParseDeviceModeError::Mode)?,
        ))
    }
}

pub(crate) fn print_help() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    Cli::command().write_help(&mut stdout)?;
    writeln!(stdout)
}

#[cfg(test)]
mod tests {
    use super::{Cli, Command, DeviceMode, ParseDeviceModeError};
    use clap::Parser;
    use clap::error::ErrorKind;
    use rgbctl::{DeviceId, Mode};

    fn parse(args: &[&str]) -> Result<Option<Command>, clap::Error> {
        Ok(Cli::try_parse_from(std::iter::once("rgbctl").chain(args.iter().copied()))?.command)
    }

    #[test]
    fn parses_supported_commands() {
        assert_eq!(
            parse(&["probe", "dram"]).unwrap(),
            Some(Command::Probe {
                device: DeviceId::Dram
            })
        );
        assert_eq!(
            parse(&["set", "dram", "off"]).unwrap(),
            Some(Command::Set {
                device: DeviceId::Dram,
                mode: Mode::Off,
            })
        );
        assert_eq!(
            parse(&["set", "dram", "rainbow"]).unwrap(),
            Some(Command::Set {
                device: DeviceId::Dram,
                mode: Mode::Rainbow,
            })
        );
        assert_eq!(
            parse(&["apply", "dram:off"]).unwrap(),
            Some(Command::Apply {
                target: DeviceMode::new(DeviceId::Dram, Mode::Off),
            })
        );
        assert_eq!(
            parse(&["apply", "dram:rainbow"]).unwrap(),
            Some(Command::Apply {
                target: DeviceMode::new(DeviceId::Dram, Mode::Rainbow),
            })
        );
    }

    #[test]
    fn parses_help_and_version() {
        assert_eq!(parse(&[]).unwrap(), None);
        assert_eq!(parse(&["-h"]).unwrap_err().kind(), ErrorKind::DisplayHelp);
        assert_eq!(
            parse(&["--help"]).unwrap_err().kind(),
            ErrorKind::DisplayHelp
        );
        assert_eq!(
            parse(&["-V"]).unwrap_err().kind(),
            ErrorKind::DisplayVersion
        );
        assert_eq!(
            parse(&["--version"]).unwrap_err().kind(),
            ErrorKind::DisplayVersion
        );
    }

    #[test]
    fn rejects_unknown_or_malformed_arguments() {
        assert!(parse(&["rainbow"]).is_err());
        assert!(parse(&["probe"]).is_err());
        assert!(parse(&["probe", "gpu"]).is_err());
        assert!(parse(&["set", "dram"]).is_err());
        assert!(parse(&["set", "dram", "on"]).is_err());
        assert!(parse(&["set", "dram", "off", "extra"]).is_err());
        assert!(parse(&["apply", "dram-off"]).is_err());
        assert!(parse(&["apply", "dram:off:extra"]).is_err());

        for value in ["dram", ":off", "dram:", "dram:off:extra"] {
            assert_eq!(
                value.parse::<DeviceMode>(),
                Err(ParseDeviceModeError::Format)
            );
        }
    }
}
