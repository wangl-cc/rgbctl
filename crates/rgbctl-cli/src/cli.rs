// SPDX-License-Identifier: GPL-2.0-or-later

use clap::{CommandFactory, Parser, Subcommand};
use rgbctl::{DeviceId, DeviceState, State};
use std::io::{self, Write};

#[derive(Debug, Parser)]
#[command(
    name = "rgbctl",
    version,
    about = "Control allowlisted RGB devices on this machine",
    disable_help_subcommand = true
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Subcommand)]
pub(crate) enum Command {
    /// Match a device without applying a state.
    Probe {
        #[arg(value_name = "DEVICE")]
        device: DeviceId,
    },
    /// Apply a complete state to a device.
    Set {
        #[arg(value_name = "DEVICE")]
        device: DeviceId,
        #[arg(value_name = "STATE")]
        state: State,
    },
    /// Apply a systemd template instance.
    Apply {
        #[arg(value_name = "DEVICE:STATE")]
        device_state: DeviceState,
    },
}

pub(crate) fn print_help() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    Cli::command().write_help(&mut stdout)?;
    writeln!(stdout)
}

#[cfg(test)]
mod tests {
    use super::{Cli, Command};
    use clap::Parser;
    use clap::error::ErrorKind;
    use rgbctl::{DeviceId, DeviceState, State};

    fn parse(args: &[&str]) -> Result<Option<Command>, clap::Error> {
        Ok(Cli::try_parse_from(std::iter::once("rgbctl").chain(args.iter().copied()))?.command)
    }

    #[test]
    fn parses_supported_commands_without_an_intermediate_action_model() {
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
                state: State::Off,
            })
        );
        assert_eq!(
            parse(&["set", "dram", "rainbow"]).unwrap(),
            Some(Command::Set {
                device: DeviceId::Dram,
                state: State::Rainbow,
            })
        );
        assert_eq!(
            parse(&["apply", "dram:off"]).unwrap(),
            Some(Command::Apply {
                device_state: DeviceState::new(DeviceId::Dram, State::Off),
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
    fn rejects_unknown_or_extra_arguments() {
        assert!(parse(&["rainbow"]).is_err());
        assert!(parse(&["probe"]).is_err());
        assert!(parse(&["probe", "gpu"]).is_err());
        assert!(parse(&["set", "dram"]).is_err());
        assert!(parse(&["set", "dram", "on"]).is_err());
        assert!(parse(&["set", "dram", "off", "extra"]).is_err());
        assert!(parse(&["apply", "dram-off"]).is_err());
        assert!(parse(&["apply", "dram:off:extra"]).is_err());
    }
}
