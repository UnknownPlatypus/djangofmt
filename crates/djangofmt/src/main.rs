use std::process::ExitCode;

use clap::Parser;

use djangofmt::args::Args;
use djangofmt::{ExitStatus, install_report_hook, run};
use djangofmt_syntax::sanitize_multiline;

// We use jemalloc for performance reasons.
// This has to be kept in sync with the Cargo.toml file section that declares a dependency on tikv-jemallocator.
#[cfg(all(
    not(target_os = "macos"),
    not(target_os = "windows"),
    not(target_os = "openbsd"),
    not(target_os = "aix"),
    not(target_os = "android"),
    any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "powerpc64",
        target_arch = "riscv64"
    ),
    feature = "use-jemalloc"
))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
fn main() -> ExitCode {
    install_report_hook();

    let args = Args::parse();

    match run(args) {
        Ok(exit_status) => exit_status.into(),
        Err(err) => {
            #[expect(clippy::print_stderr, reason = "last-resort error output before exit")]
            {
                // Unhandled error from djangofmt.
                eprintln!("djangofmt failed");
                // Indented, so that a line break in a config value cannot pass for a report line.
                let message = sanitize_multiline(err.to_string()).replace('\n', "\n  ");
                eprintln!("  Error: {message}");
            }
            ExitStatus::Error.into()
        }
    }
}
