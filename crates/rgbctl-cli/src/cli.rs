use std::error::Error;

use clap::{Args, Parser, builder::Styles};
use rgbctl::DeviceSelector;

use crate::EXIT_TEMPFAIL;

#[derive(Clone, Debug, Eq, PartialEq, Parser)]
#[command(
    name = "rgbctl",
    version,
    about = "OpenRGB-derived one-shot RGB controller for Linux",
    after_help = exit_codes_help(),
    disable_help_subcommand = true
)]
pub(crate) enum Command {
    /// List discovered RGB devices and their supported modes, optionally filtered by target.
    List { target: Option<DeviceSelector> },
    /// Apply a device-specific lighting mode to matching devices.
    Set(TargetMode),
    /// Apply a systemd template instance (`TARGET:MODE`).
    #[command(hide = true)]
    Apply {
        #[arg(value_name = "TARGET:MODE", value_parser = parse_instance)]
        instance: TargetMode,
    },
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct TargetMode {
    pub(crate) target: DeviceSelector,
    pub(crate) mode: String,
}

fn parse_instance(value: &str) -> Result<TargetMode, Box<dyn Error + Send + Sync>> {
    let (target, mode) = value
        .rsplit_once(':')
        .filter(|(target, mode)| !target.is_empty() && !mode.is_empty())
        .ok_or("expected TARGET:MODE, for example dram:off or dram-0:rainbow")?;
    Ok(TargetMode {
        target: target.parse()?,
        mode: mode.to_owned(),
    })
}

fn exit_codes_help() -> String {
    let styles = Styles::styled();
    let header = styles.get_header();
    let literal = styles.get_literal();
    format!(
        "\
{header}Exit codes:{header:#}
  {literal}0{literal:#}   Success
  {literal}1{literal:#}   Operation failed
  {literal}2{literal:#}   Invalid command-line arguments
  {literal}{EXIT_TEMPFAIL}{literal:#}  Temporary failure before hardware access. Retry later."
    )
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
