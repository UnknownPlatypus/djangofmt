use djangofmt_syntax::{span, strip_bom};
use miette::SourceSpan;

use crate::fix::{Edit, Fix};
use crate::lint_context::LintContext;
use crate::suppression::IgnoreComment;
use crate::violation::Violation;

pub fn delete_attr_fix(ctx: &LintContext<'_>, name: &str, value_str: &str, quoted: bool) -> Fix {
    let source = ctx.source();
    let name_start = ctx.source_offset(name);
    let attr_end = ctx.source_end(value_str) + usize::from(quoted);

    let rest = &source[attr_end..];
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

pub fn delete_comment(ctx: &LintContext<'_>, comment: &str) -> Edit {
    let source = ctx.source();
    let start = ctx.source_offset(comment);
    let end = ctx.source_end(comment);

    let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = source[end..]
        .find('\n')
        .map_or(source.len(), |i| end + i + 1);

    let before = strip_bom(&source[line_start..start]);
    let standalone =
        before.trim_ascii().is_empty() && source[end..line_end].trim_ascii().is_empty();
    let (delete_start, delete_end) = if standalone {
        (start - before.len(), line_end)
    } else {
        (start, end)
    };
    Edit::deletion(span(delete_start, delete_end - delete_start))
}

#[derive(Debug)]
pub struct CodesDeletion {
    pub span: SourceSpan,
    pub fix: Fix,
    pub whole_comment: bool,
}

impl CodesDeletion {
    pub fn report(self, ctx: &LintContext<'_>, violation: &impl Violation) {
        let mut guard = ctx.report_diagnostic(violation, self.span);
        guard.set_fix(self.fix);
    }
}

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
        let span = match codes {
            [only] => ctx.source_span(only),
            _ => ctx.source_span(comment.raw),
        };
        let edit = delete_comment(ctx, comment.raw);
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
