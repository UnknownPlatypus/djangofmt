use miette::{
    GraphicalReportHandler, GraphicalTheme, MietteHandlerOpts, SourceCode, SourceSpan, SpanContents,
};
use textwrap::{WordSeparator, WordSplitter};

/// Narrow a `usize` byte offset or length to the `u32` `oxc-miette` stores.
///
/// Files larger than 4 GiB are not a supported input, so this saturates.
#[must_use]
pub fn clamp_offset(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

const WORD_SEPARATOR: WordSeparator = WordSeparator::AsciiSpace;
const WORD_SPLITTER: WordSplitter = WordSplitter::NoHyphenation;
const BREAK_WORDS: bool = false;

/// A graphical handler that keeps URLs unbroken when wrapping.
#[must_use]
pub fn graphical_handler(theme: GraphicalTheme) -> GraphicalReportHandler {
    GraphicalReportHandler::new_themed(theme)
        .with_word_separator(WORD_SEPARATOR)
        .with_word_splitter(WORD_SPLITTER)
        .with_break_words(BREAK_WORDS)
}

/// Terminal-detecting handler options with the wrap policy of [`graphical_handler`].
#[must_use]
pub fn handler_opts() -> MietteHandlerOpts {
    MietteHandlerOpts::new()
        .word_separator(WORD_SEPARATOR)
        .word_splitter(WORD_SPLITTER)
        .break_words(BREAK_WORDS)
}

/// Build a [`SourceSpan`] from `usize` byte offsets.
#[must_use]
pub fn span(start: usize, len: usize) -> SourceSpan {
    SourceSpan::new(clamp_offset(start).into(), clamp_offset(len))
}

/// 1-based line and column where `span` starts in `source`.
#[must_use]
pub fn line_column(source: &impl SourceCode, span: SourceSpan) -> (usize, usize) {
    source.read_span(&span, 0, 0).map_or((0, 0), |contents| {
        (contents.line() + 1, contents.column() + 1)
    })
}
