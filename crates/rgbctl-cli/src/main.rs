// SPDX-License-Identifier: GPL-2.0-or-later

//! One-shot CLI frontend for `rgbctl`.

mod cli;

use clap::Parser;
use cli::{Cli, Command, DeviceMode};
use rgbctl::{DeviceController, DeviceId, RetryDisposition};
use std::error::Error as StdError;
use std::io;
use std::process::ExitCode;

const EXIT_TEMPFAIL: u8 = 75;

fn probe(device_id: DeviceId) -> Result<(), rgbctl::Error> {
    let mut controller = DeviceController::open(device_id)?;
    controller.verify()?;
    println!(
        "probe: OK ({device_id}; {}; {}; no state changes)",
        controller.path().display(),
        controller.target_label()
    );
    Ok(())
}

fn set(target: DeviceMode) -> Result<(), rgbctl::Error> {
    let mut controller = DeviceController::open(target.device())?;
    controller.apply(target.mode())?;
    println!(
        "set: OK ({}={}; {}; {})",
        target.device(),
        target.mode(),
        controller.path().display(),
        controller.target_label()
    );
    Ok(())
}

fn run(command: Command) -> Result<(), rgbctl::Error> {
    match command {
        Command::Probe { device } => probe(device),
        Command::Set { device, mode } => set(DeviceMode::new(device, mode)),
        Command::Apply { target } => set(target),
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
