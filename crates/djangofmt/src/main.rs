use std::process::ExitCode;

use clap::Parser;

use djangofmt::args::Args;
use djangofmt::{ExitStatus, install_report_hook, run};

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

    // The parsers recurse per nesting level, so give workers the main thread's 8 MiB stack,
    // not rayon's 2 MiB default that aborts on templates a single-file run handles.
    rayon::ThreadPoolBuilder::new()
        .stack_size(8 * 1024 * 1024)
        .build_global()
        .expect("the global rayon pool is built only here");

    match run(args) {
        Ok(exit_status) => exit_status.into(),
        Err(err) => {
            #[expect(clippy::print_stderr, reason = "last-resort error output before exit")]
            {
                // Unhandled error from djangofmt.
                eprintln!("djangofmt failed");
                eprintln!("  Error: {err}");
            }
            ExitStatus::Error.into()
        }
    }
}
