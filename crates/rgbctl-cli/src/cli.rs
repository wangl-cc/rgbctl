use clap::{CommandFactory, Parser, Subcommand};
use rgbctl::{DeviceSelector, ParseDeviceSelectorError};
use std::error::Error as StdError;
use std::fmt;
use std::io::{self, Write};
use std::str::FromStr;

const EXIT_CODES_HELP: &str = "\
Exit codes:
  0   Success
  1   Runtime error (no matching devices, bus error, unsupported mode, or write failure)
  2   Invalid CLI arguments or malformed TARGET:MODE
  75  Temporary pre-access failure (EX_TEMPFAIL; bus/device not ready or lock busy)";

#[derive(Debug, Parser)]
#[command(
    name = "rgbctl",
    version,
    about = "OpenRGB-derived one-shot RGB controller for Linux",
    after_help = EXIT_CODES_HELP,
    disable_help_subcommand = true
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

#[derive(Clone, Debug, Eq, PartialEq, Subcommand)]
pub(crate) enum Command {
    /// List discovered RGB devices and their supported modes.
    List,
    /// Discover and match devices without changing lighting state.
    Probe {
        #[arg(value_name = "TARGET")]
        target: DeviceSelector,
    },
    /// Apply a device-specific lighting mode to matching devices.
    Set {
        #[arg(value_name = "TARGET")]
        target: DeviceSelector,
        #[arg(value_name = "MODE")]
        mode: String,
    },
    /// Apply a systemd template instance (`TARGET:MODE`).
    Apply {
        #[arg(value_name = "TARGET:MODE")]
        instance: TargetMode,
    },
}

/// Parsed `TARGET:MODE` value used by `rgbctl apply` and `rgbctl@.service`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TargetMode {
    target: DeviceSelector,
    mode: String,
}

impl TargetMode {
    pub(crate) fn new(target: DeviceSelector, mode: impl Into<String>) -> Self {
        Self {
            target,
            mode: mode.into(),
        }
    }

    pub(crate) fn target(&self) -> &DeviceSelector {
        &self.target
    }

    pub(crate) fn mode(&self) -> &str {
        &self.mode
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ParseTargetModeError {
    Format,
    Target(ParseDeviceSelectorError),
}

impl fmt::Display for ParseTargetModeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format => {
                formatter.write_str("expected TARGET:MODE, for example dram:off or dram-0:rainbow")
            }
            Self::Target(error) => error.fmt(formatter),
        }
    }
}

impl StdError for ParseTargetModeError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Format => None,
            Self::Target(error) => Some(error),
        }
    }
}

impl FromStr for TargetMode {
    type Err = ParseTargetModeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some((target, mode)) = value.rsplit_once(':') else {
            return Err(ParseTargetModeError::Format);
        };
        if target.is_empty() || mode.is_empty() {
            return Err(ParseTargetModeError::Format);
        }
        Ok(Self::new(
            target.parse().map_err(ParseTargetModeError::Target)?,
            mode,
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
    use super::{Cli, Command, ParseTargetModeError, TargetMode};
    use clap::Parser;
    use clap::error::ErrorKind;
    use rgbctl::{DeviceSelector, DeviceType};

    fn parse(args: &[&str]) -> Result<Option<Command>, clap::Error> {
        Ok(Cli::try_parse_from(std::iter::once("rgbctl").chain(args.iter().copied()))?.command)
    }

    #[test]
    fn parses_supported_commands() {
        assert_eq!(parse(&["list"]).unwrap(), Some(Command::List));
        assert_eq!(
            parse(&["probe", "dram"]).unwrap(),
            Some(Command::Probe {
                target: DeviceSelector::Type(DeviceType::Dram),
            })
        );
        assert_eq!(
            parse(&["probe", "dram-1"]).unwrap(),
            Some(Command::Probe {
                target: DeviceSelector::Id("dram-1".to_owned()),
            })
        );
        assert_eq!(
            parse(&["set", "dram", "off"]).unwrap(),
            Some(Command::Set {
                target: DeviceSelector::Type(DeviceType::Dram),
                mode: "off".to_owned(),
            })
        );
        assert_eq!(
            parse(&["set", "dram-1", "rainbow"]).unwrap(),
            Some(Command::Set {
                target: DeviceSelector::Id("dram-1".to_owned()),
                mode: "rainbow".to_owned(),
            })
        );
        assert_eq!(
            parse(&["apply", "dram:off"]).unwrap(),
            Some(Command::Apply {
                instance: TargetMode::new(DeviceSelector::Type(DeviceType::Dram), "off"),
            })
        );
        assert_eq!(
            parse(&["apply", "dram-1:rainbow"]).unwrap(),
            Some(Command::Apply {
                instance: TargetMode::new(DeviceSelector::Id("dram-1".to_owned()), "rainbow"),
            })
        );
        assert_eq!(
            parse(&["apply", "dram-0000:01:00.0:off"]).unwrap(),
            Some(Command::Apply {
                instance: TargetMode::new(
                    DeviceSelector::Id("dram-0000:01:00.0".to_owned()),
                    "off"
                ),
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
        assert!(parse(&["probe", "unknown"]).is_err());
        assert!(parse(&["set", "dram"]).is_err());
        assert!(parse(&["set", "dram", "off", "extra"]).is_err());
        assert!(parse(&["apply", "dram-off"]).is_err());
        assert!(parse(&["apply", "dram:off:extra"]).is_err());

        for value in ["dram", ":off", "dram:"] {
            assert_eq!(
                value.parse::<TargetMode>(),
                Err(ParseTargetModeError::Format)
            );
        }
        assert!(matches!(
            "dram:off:extra".parse::<TargetMode>(),
            Err(ParseTargetModeError::Target(_))
        ));
    }
}
