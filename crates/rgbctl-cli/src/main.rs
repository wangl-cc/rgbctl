//! One-shot CLI frontend for `rgbctl`.

mod cli;
mod target;

use std::{error::Error as StdError, fmt, process::ExitCode};

use clap::Parser;
use cli::Command;
use rgbctl::{DeviceHandle, DeviceSummary, RetryDisposition, UnavailableDevice, UnavailableReason};

use crate::target::{DeviceSelector, device_name, device_type_name};

const EXIT_TEMPFAIL: u8 = 75;

#[derive(Debug)]
enum CommandError {
    Core(rgbctl::Error),
    NoMatchingDevices(String),
}

impl CommandError {
    fn retry_disposition(&self) -> RetryDisposition {
        match self {
            Self::Core(error) => error.retry_disposition(),
            Self::NoMatchingDevices(_) => RetryDisposition::Never,
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(
                error @ (rgbctl::Error::Unavailable { id, .. }
                | rgbctl::Error::UnsupportedMode { id, .. }
                | rgbctl::Error::Apply { id, .. }),
            ) => write!(formatter, "{}: {error}", device_name(id)),
            Self::Core(error) => error.fmt(formatter),
            Self::NoMatchingDevices(target) => {
                write!(formatter, "no discovered devices matched target {target:?}")
            }
        }
    }
}

impl StdError for CommandError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            // `Display` already includes the core message, so continue with its cause.
            Self::Core(error) => error.source(),
            Self::NoMatchingDevices(_) => None,
        }
    }
}

impl From<rgbctl::Error> for CommandError {
    fn from(error: rgbctl::Error) -> Self {
        Self::Core(error)
    }
}

impl From<rgbctl::DiscoveryError> for CommandError {
    fn from(error: rgbctl::DiscoveryError) -> Self {
        Self::Core(error.into())
    }
}

fn main() -> ExitCode {
    let result = match Command::parse() {
        Command::List { target } => list(target.as_ref()),
        Command::Set(args) | Command::Apply { instance: args } => set(&args.target, &args.mode),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report_error(&error);
            runtime_exit_code(error.retry_disposition())
        }
    }
}

fn list(target: Option<&DeviceSelector>) -> Result<(), CommandError> {
    let devices = rgbctl::discover()?;
    let summaries = devices.iter().flatten().map(DeviceHandle::summary);
    print!("{}", render_list(summaries, unavailable(&devices), target)?);
    Ok(())
}

fn set(target: &DeviceSelector, mode: &str) -> Result<(), CommandError> {
    let mut devices = rgbctl::discover()?;
    let result = rgbctl::apply(&mut devices, |id| target.matches(id), mode);
    eprint!("{}", render_skipped(&result, unavailable(&devices), target));
    print!("{}", render_set(&result?, target, mode)?);
    Ok(())
}

fn unavailable(
    devices: &[Result<DeviceHandle, UnavailableDevice>],
) -> impl Iterator<Item = &UnavailableDevice> {
    devices.iter().filter_map(|entry| entry.as_ref().err())
}

/// Renders the devices matching `target`, or every device when there is no target.
///
/// Unavailable devices count as matches, so that their cause can be inspected.
fn render_list<'a>(
    devices: impl IntoIterator<Item = &'a DeviceSummary>,
    unavailable: impl IntoIterator<Item = &'a UnavailableDevice>,
    target: Option<&DeviceSelector>,
) -> Result<String, CommandError> {
    let selected = |id| target.is_none_or(|target| target.matches(id));
    let mut output = String::new();
    for device in devices.into_iter().filter(|device| selected(&device.id)) {
        output += &format!(
            "{} [{}]: {} ({}) modes=[{}]\n",
            device_name(&device.id),
            device_type_name(device.id.device_type),
            device.name,
            device.location,
            device.supported_modes.join(", ")
        );
    }
    for device in unavailable
        .into_iter()
        .filter(|device| selected(&device.id))
    {
        output += &describe_unavailable(device);
        output.push('\n');
    }
    match target {
        Some(target) if output.is_empty() => {
            Err(CommandError::NoMatchingDevices(target.to_string()))
        }
        None if output.is_empty() => Ok("no supported RGB devices found\n".to_owned()),
        _ => Ok(output),
    }
}

/// Renders warnings for the incompatible devices that `set` left out.
///
/// A failed write still warrants them, because its progress counts only the
/// devices that were attempted. Failures before the first write do not.
fn render_skipped<'a>(
    result: &Result<Vec<DeviceSummary>, rgbctl::Error>,
    unavailable: impl IntoIterator<Item = &'a UnavailableDevice>,
    target: &DeviceSelector,
) -> String {
    if !matches!(result, Ok(_) | Err(rgbctl::Error::Apply { .. })) {
        return String::new();
    }
    unavailable
        .into_iter()
        .filter(|device| device.reason == UnavailableReason::Incompatible)
        .filter(|device| target.matches(&device.id))
        .map(|device| format!("warning: skipped {}\n", describe_unavailable(device)))
        .collect()
}

/// Describes an unavailable device and its full cause on one line.
fn describe_unavailable(device: &UnavailableDevice) -> String {
    let reason = match device.reason {
        UnavailableReason::Incompatible => "incompatible",
        UnavailableReason::Unverified => "unverified",
    };
    let mut description = format!(
        "{} [{}]: {reason} ({}): {}",
        device_name(&device.id),
        device_type_name(device.id.device_type),
        device.location,
        device.source
    );
    let mut source = device.source.source();
    while let Some(cause) = source {
        description += &format!(": {cause}");
        source = cause.source();
    }
    description
}

/// Renders the devices changed by `set`, rejecting a target that matched none.
fn render_set(
    applied: &[DeviceSummary],
    target: &DeviceSelector,
    mode: &str,
) -> Result<String, CommandError> {
    if applied.is_empty() {
        return Err(CommandError::NoMatchingDevices(target.to_string()));
    }
    Ok(applied
        .iter()
        .map(|device| {
            format!(
                "set: OK ({}={mode}; {}; {})\n",
                device_name(&device.id),
                device.name,
                device.location
            )
        })
        .collect())
}

fn report_error(error: &(dyn StdError + 'static)) {
    eprintln!("error: {error}");
    let mut source = error.source();
    while let Some(cause) = source {
        eprintln!("  caused by: {cause}");
        source = cause.source();
    }
}

fn runtime_exit_code(disposition: RetryDisposition) -> ExitCode {
    match disposition {
        RetryDisposition::AfterDelay => ExitCode::from(EXIT_TEMPFAIL),
        _ => ExitCode::FAILURE,
    }
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
