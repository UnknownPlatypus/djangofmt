use std::borrow::Cow;

use djangofmt_syntax::dtl::tag_names;
use djangofmt_syntax::{NAMESPACE, TEMPLATE_COMMENT};
use markup_fmt::ast::Root;

use crate::Checker;
use crate::fix::{Edit, Fix, FixAvailability};
use crate::registry::{Rule, RuleCategory};
use crate::rules::helpers::{contains_interpolation, enclosing_comment};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for `{# #}` comments that span several lines in Django templates.
///
/// ## Why is this bad?
/// Django only recognizes a `{# #}` comment that opens and closes on the same line. One that spans
/// several lines is plain text: it shows up in the rendered page, and the tags and variables inside
/// it are still evaluated.
///
/// Libraries that patch Django's lexer to accept multi-line tags, such as django-components, make
/// these comments work. Turn the rule off in a project that uses one.
///
/// ## Example
/// ```html
/// {# The total includes VAT.
///    Shipping is added at checkout. #}
/// <p>{{ total }}</p>
/// ```
///
/// Use instead:
/// ```html
/// {% comment %} The total includes VAT.
///    Shipping is added at checkout. {% endcomment %}
/// <p>{{ total }}</p>
/// ```
///
/// ## Fix safety
/// The fix is marked as unsafe because it changes the rendered page: the text of the comment
/// disappears from it.
///
/// ## References
/// - [Django documentation: comments](https://docs.djangoproject.com/en/stable/ref/templates/language/#comments)
/// - [Django documentation: the `comment` tag](https://docs.djangoproject.com/en/stable/ref/templates/builtins/#comment)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(stable_since = "NEXT_DJANGOFMT_VERSION")]
pub struct MultilineComment {
    pub remedy: Remedy,
}

/// What to do about the comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    CommentTag,
    SingleLines,
    /// `{% blocktranslate %}` raises on a comment of either kind.
    MoveOut,
}

impl Violation for MultilineComment {
    const RULE: Rule = Rule::MultilineComment;
    const CATEGORY: RuleCategory = RuleCategory::Correctness;
    const FIX_AVAILABILITY: FixAvailability = FixAvailability::Sometimes;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        "Multi-line `{# #}` comment".into()
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        Some(
            match self.remedy {
                Remedy::CommentTag => "Use a `{% comment %}` block instead",
                Remedy::SingleLines => "Use single-line `{# #}` comments instead",
                Remedy::MoveOut => "Move it out of the `{% blocktranslate %}` block",
            }
            .into(),
        )
    }

    fn fix_title(&self) -> Option<&'static str> {
        Some("Replace with a `{% comment %}` block")
    }
}

/// The caller guarantees a Django template.
pub fn check(checker: &Checker<'_>, root: &Root<'_>) {
    // shortcut: the parser does not index the comments in attribute values, HTML comments,
    // or the bodies of `<script>`, `<style>`, `<pre>` and `<textarea>`,
    // report them once rules can read the tokens of Django's lexer.
    for body in &root.jinja_comments {
        if body.contains('\n') {
            report(checker, body);
        }
    }
}

#[cold]
fn report(checker: &Checker<'_>, body: &str) {
    let comment = enclosing_comment(checker.context(), TEMPLATE_COMMENT, body);
    let source = checker.context().source();
    let before = &source[..checker.source_offset(comment)];
    let after = &source[checker.source_end(comment)..];

    // `{% blocktranslate %}` allows no tag but `{% plural %}` in its body, so the last one tells.
    let in_blocktranslate = matches!(
        tag_names(before).last(),
        Some("blocktranslate" | "blocktrans" | "plural")
    );
    // `{% extends %}` has to be the first tag of the template.
    let precedes_extends = tag_names(after).next() == Some("extends");
    let remedy = if in_blocktranslate {
        Remedy::MoveOut
    } else if precedes_extends
        // Only a `{# #}` comment carries a directive.
        || markup_fmt::parse_directive(body, NAMESPACE, &[]).is_some()
        // The template may need a tag that runs, and a `{% endcomment %}` would end the block early.
        || contains_interpolation(body)
        // Django would read `{{% endcomment %}` as the start of a variable.
        || body.ends_with('{')
    {
        Remedy::SingleLines
    } else {
        Remedy::CommentTag
    };

    let first_line = comment.lines().next().unwrap_or(comment);
    let mut guard = checker.report_diagnostic(
        &MultilineComment { remedy },
        checker.source_span(first_line),
    );
    if remedy == Remedy::CommentTag {
        guard.set_fix(Fix::unsafe_edit(Edit::replacement(
            format!("{{% comment %}}{body}{{% endcomment %}}"),
            checker.source_span(comment),
        )));
    }
}
