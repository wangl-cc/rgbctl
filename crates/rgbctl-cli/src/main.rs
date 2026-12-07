// SPDX-License-Identifier: GPL-2.0-or-later

//! One-shot CLI frontend for `rgbctl`.

mod cli;

use clap::Parser;
use cli::{Cli, Command};
use rgbctl::{DeviceRegistry, DeviceSelector, RetryDisposition};
use std::error::Error as StdError;
use std::io;
use std::process::ExitCode;

const EXIT_TEMPFAIL: u8 = 75;

fn format_modes(modes: &[rgbctl::ModeInfo]) -> String {
    modes
        .iter()
        .map(|mode| mode.name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn list() -> Result<(), rgbctl::Error> {
    let registry = DeviceRegistry::discover()?;
    let summaries = registry.summaries();
    if summaries.is_empty() {
        println!("no supported RGB devices found");
        return Ok(());
    }
    for device in summaries {
        println!(
            "{} [{}]: {} ({}) modes=[{}]",
            device.id,
            device.device_type,
            device.name,
            device.location,
            format_modes(device.supported_modes)
        );
    }
    Ok(())
}

fn probe(target: &DeviceSelector) -> Result<(), rgbctl::Error> {
    let mut registry = DeviceRegistry::discover()?;
    let verified = registry.verify(target)?;
    for device in verified {
        println!(
            "probe: OK ({}; {}; {}; no state changes)",
            device.id, device.name, device.location
        );
    }
    Ok(())
}

fn set(target: &DeviceSelector, mode: &str) -> Result<(), rgbctl::Error> {
    let mut registry = DeviceRegistry::discover()?;
    let applied = registry.apply(target, mode)?;
    for device in applied {
        println!(
            "set: OK ({}={mode}; {}; {})",
            device.id, device.name, device.location
        );
    }
    Ok(())
}

fn run(command: Command) -> Result<(), rgbctl::Error> {
    match command {
        Command::List => list(),
        Command::Probe { target } => probe(&target),
        Command::Set { target, mode } => set(&target, &mode),
        Command::Apply { instance } => set(instance.target(), instance.mode()),
    }
}

fn report_error(error: &(dyn StdError + 'static)) {
    eprintln!("error: {error}");
    let mut source = error.source();
    while let Some(cause) = source {
        eprintln!("  caused by: {cause}");
        source = cause.source();
    }
}

fn failure_exit_status(disposition: RetryDisposition) -> u8 {
    match disposition {
        RetryDisposition::AfterDelay => EXIT_TEMPFAIL,
        _ => 1,
    }
}

fn hardware_exit_code(error: &rgbctl::Error) -> ExitCode {
    ExitCode::from(failure_exit_status(error.retry_disposition()))
}

fn io_exit_code(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report_error(&error);
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let Some(command) = Cli::parse().command else {
        return io_exit_code(cli::print_help());
    };

    match run(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report_error(&error);
            hardware_exit_code(&error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EXIT_TEMPFAIL, failure_exit_status};
    use rgbctl::RetryDisposition;

    #[test]
    fn retry_dispositions_map_to_the_process_protocol() {
        assert_eq!(failure_exit_status(RetryDisposition::Never), 1);
        assert_eq!(
            failure_exit_status(RetryDisposition::AfterDelay),
            EXIT_TEMPFAIL
        );
    }
}
