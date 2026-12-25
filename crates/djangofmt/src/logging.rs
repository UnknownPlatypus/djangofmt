use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::format;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_tree::time::Uptime;

#[derive(Debug, Default, PartialOrd, Ord, PartialEq, Eq, Copy, Clone)]
pub enum LogLevel {
    /// No output ([`LevelFilter::OFF`]).
    Quiet,
    /// All user-facing output ([`LevelFilter::INFO`]).
    #[default]
    Default,
    /// All outputs ([`LevelFilter::DEBUG`]).
    Verbose,
}

impl LogLevel {
    const fn level_filter(self) -> LevelFilter {
        match self {
            Self::Default => LevelFilter::INFO,
            Self::Verbose => LevelFilter::DEBUG,
            Self::Quiet => LevelFilter::OFF,
        }
    }
}

pub fn setup_tracing(level: LogLevel) {
    let filter = level.level_filter();

    if level == LogLevel::Verbose {
        tracing_subscriber::registry()
            .with(
                tracing_tree::HierarchicalLayer::default()
                    .with_indent_lines(true)
                    .with_indent_amount(2)
                    .with_bracketed_fields(true)
                    .with_thread_ids(true)
                    .with_targets(true)
                    .with_writer(|| Box::new(std::io::stderr()))
                    .with_timer(Uptime::default())
                    .with_filter(filter),
            )
            .init();
    } else {
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(std::io::stderr)
                    // Keeps the colors of the reports, whose untrusted text is already sanitized.
                    .with_ansi_sanitization(false)
                    .event_format(
                        format()
                            .compact()
                            .without_time()
                            .with_target(false)
                            .with_level(false),
                    )
                    .with_filter(filter),
            )
            .init();
    }
}
