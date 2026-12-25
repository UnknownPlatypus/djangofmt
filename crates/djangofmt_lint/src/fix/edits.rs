use djangofmt_syntax::span;
use miette::SourceSpan;

use crate::fix::{Edit, Fix};
use crate::lint_context::LintContext;
use crate::suppression::IgnoreComment;
use crate::violation::Violation;

/// Builds a safe fix that deletes a whole native attribute (e.g. `type="text/javascript"`).
///
/// Removes the full attribute name, `=` and value, absorbing the whitespace that separates it
/// from the previous token, and the blanks up to a closing `>`, so that deleting the last
/// attribute leaves `<div>` rather than `<div >`.
///
/// Line breaks before the `>` are kept, so a multi-line tag keeps its shape, and so is the
/// space before a self-closing `/>`, which is idiomatic.
///
/// `name` and `value_str` are the attribute's name and value slices.
/// `quoted` indicates whether the value is wrapped in quotes (to include it in the deletion).
pub fn delete_attr_fix(ctx: &LintContext<'_>, name: &str, value_str: &str, quoted: bool) -> Fix {
    let source = ctx.source();
    let name_start = ctx.source_offset(name);
    let attr_end = ctx.source_end(value_str) + usize::from(quoted);

    let rest = &source[attr_end..];
    // Glued to the next token (`class=""{% if x %}`): the whitespace before the attribute
    // is the only separator left, so it stays.
    let glued = !rest.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'));
    let fix_start = if glued {
        name_start
    } else {
        source[..name_start].trim_ascii_end().len()
    };
    let fix_end = match rest.trim_start_matches([' ', '\t']) {
        rest if rest.starts_with('>') => source.len() - rest.len(),
        _ => attr_end,
    };
    Fix::safe_edit(Edit::deletion(span(fix_start, fix_end - fix_start)))
}

/// An edit deleting a comment, and its line when it has the line to itself.
///
/// ```diff
/// -{# djangofmt: ignore[gone-rule] #}
///  <form method="yes"></form>
/// ```
///
/// When sharing a line, only the comment goes. Surrounding whitespaces are kept.
///
/// ```diff
/// -<div> {# djangofmt: ignore[gone-rule] #} <p>hi</p></div>
/// +<div>  <p>hi</p></div>
/// ```
pub fn delete_comment(ctx: &LintContext<'_>, comment: &str) -> Edit {
    let source = ctx.source();
    let start = ctx.source_offset(comment);
    let end = ctx.source_end(comment);

    // Only the blanks around the comment are read: its line can be the whole file.
    let is_blank = |c: char| c.is_ascii_whitespace() && c != '\n';
    let before = source[..start].trim_end_matches(is_blank);
    let after = source[end..].trim_start_matches(is_blank);

    // A BOM belongs to the file rather than to the line.
    // It neither keeps the comment from being standalone, nor goes away with the line.
    let line_before = before.strip_suffix('\u{feff}').unwrap_or(before);
    let standalone = (line_before.is_empty() || line_before.ends_with('\n'))
        && (after.is_empty() || after.starts_with('\n'));
    let (delete_start, delete_end) = if standalone {
        let rest = after.strip_prefix('\n').unwrap_or(after);
        (before.len(), source.len() - rest.len())
    } else {
        (start, end)
    };
    Edit::deletion(span(delete_start, delete_end - delete_start))
}

/// The outcome of [`delete_codes_or_comment`].
#[derive(Debug)]
pub struct CodesDeletion {
    /// The span to report the violation on.
    pub span: SourceSpan,
    pub fix: Fix,
    /// Nothing would remain, so the whole comment goes.
    pub whole_comment: bool,
}

impl CodesDeletion {
    /// Report `violation` on the deletion's span, fixed by the deletion.
    pub fn report(self, ctx: &LintContext<'_>, violation: &impl Violation) {
        let mut guard = ctx.report_diagnostic(violation, self.span);
        guard.set_fix(self.fix);
    }
}

/// Drops from an ignore comment's codes the ones `remove` accepts, given each code and its index.
///
/// When one code is dropped, only that entry and its comma are removed:
///
/// ```diff
/// -{# djangofmt: ignore[not-a-rule, invalid-attr-value] #}
/// +{# djangofmt: ignore[invalid-attr-value] #}
/// ```
///
/// When several codes go but some stay, the list is rewritten:
///
/// ```diff
/// -{# djangofmt: ignore[not-a-rule, invalid-attr-value, nor-this, empty-attr-value] #}
/// +{# djangofmt: ignore[invalid-attr-value, empty-attr-value] #}
/// ```
///
/// When nothing remains, the whole comment goes, an unsafe fix if a reason goes with it:
///
/// ```diff
/// -{# djangofmt: file-ignore[nonexistent-rule, also-not-a-rule] #}
///  <form method="yes"></form>
/// ```
pub fn delete_codes_or_comment(
    ctx: &LintContext<'_>,
    comment: &IgnoreComment<'_>,
    mut remove: impl FnMut(usize, &str) -> bool,
) -> CodesDeletion {
    let codes = comment.directive.codes();
    let (removed, remaining): (Vec<_>, Vec<_>) = codes
        .iter()
        .copied()
        .enumerate()
        .partition(|&(index, code)| remove(index, code));
    debug_assert!(
        !removed.is_empty(),
        "`remove` must accept at least one code"
    );
    if remaining.is_empty() {
        // A lone code is reported on the code itself, a list on the whole comment.
        let span = match codes {
            [only] => ctx.source_span(only),
            _ => ctx.source_span(comment.raw),
        };
        let edit = delete_comment(ctx, comment.raw);
        // Only the author can tell whether the reason still says something worth keeping.
        let fix = if comment.has_reason() {
            Fix::unsafe_edit(edit)
        } else {
            Fix::safe_edit(edit)
        };
        return CodesDeletion {
            span,
            fix,
            whole_comment: true,
        };
    }
    if let &[(index, code)] = removed.as_slice() {
        let (start, end) = codes.get(index + 1).map_or_else(
            || (ctx.source_end(codes[index - 1]), ctx.source_end(code)),
            |next| (ctx.source_offset(code), ctx.source_offset(next)),
        );
        return CodesDeletion {
            span: ctx.source_span(code),
            fix: Fix::safe_edit(Edit::deletion(span(start, end - start))),
            whole_comment: false,
        };
    }
    let (start, end) = (
        ctx.source_offset(codes[0]),
        ctx.source_end(codes[codes.len() - 1]),
    );
    let remaining: Vec<&str> = remaining.into_iter().map(|(_, code)| code).collect();
    CodesDeletion {
        span: ctx.source_span(comment.raw),
        fix: Fix::safe_edit(Edit::replacement(
            remaining.join(", "),
            span(start, end - start),
        )),
        whole_comment: false,
    }
}
