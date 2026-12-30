use std::borrow::Cow;

use djangofmt_syntax::dtl::{bits, is_space};
use markup_fmt::ast::{JinjaBlock, JinjaTagOrChildren};

use crate::Checker;
use crate::fix::{Edit, Fix, FixAvailability};
use crate::registry::{Rule, RuleCategory};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for `{% blocktranslate %}` / `{% blocktrans %}` blocks that omit the `trimmed` option.
///
/// ## Why is this bad?
/// Without `trimmed`, indentation and whitespace inside the block become part of the translation
/// string in `.po` files. Reformatting the template then reorders bytes inside translatable
/// strings, producing noisy translation diffs on every reformat.
///
/// ## Example
///
/// ```html
/// {% blocktranslate %}This string will have {{ value }} inside.{% endblocktranslate %}
/// ```
///
/// Use instead:
///
/// ```html
/// {% blocktranslate trimmed %}This string will have {{ value }} inside.{% endblocktranslate %}
/// ```
///
/// ## Fix safety
/// The fix is safe when the block is a single line with no leading or trailing whitespace and no
/// `{% plural %}` part, as `trimmed` then changes nothing.
///
/// Otherwise it is unsafe: `trimmed` strips the text and joins its lines, which changes the
/// rendered whitespace and the translation string (`msgid`). Existing translations stop matching
/// until the message catalogs are regenerated and updated.
///
/// ## References
/// - [Django documentation: `blocktranslate`](https://docs.djangoproject.com/en/stable/topics/i18n/translation/#std-templatetag-blocktranslate)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(stable_since = "0.2.8")]
pub struct UntrimmedBlocktranslate;

impl Violation for UntrimmedBlocktranslate {
    const RULE: Rule = Rule::UntrimmedBlocktranslate;
    const CATEGORY: RuleCategory = RuleCategory::Correctness;
    const FIX_AVAILABILITY: FixAvailability = FixAvailability::Always;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        "Missing `trimmed` on `{% blocktranslate %}`".into()
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        Some("Add `trimmed` to the opening tag".into())
    }

    fn fix_title(&self) -> Option<&'static str> {
        Some("Add trimmed")
    }
}

/// The caller guarantees a `{% blocktranslate %}` or `{% blocktrans %}` block,
/// and passes its opener's `name`, a slice of the opener.
pub fn check<T>(checker: &Checker<'_>, block: &JinjaBlock<'_, T>, name: &str) {
    let (Some(JinjaTagOrChildren::Tag(opener)), Some(JinjaTagOrChildren::Tag(closer))) =
        (block.body.first(), block.body.last())
    else {
        return;
    };
    if bits(opener.content).contains(&"trimmed") {
        return;
    }
    let body = checker
        .context()
        .source()
        .get(checker.source_end(opener.content)..checker.source_offset(closer.content))
        .and_then(|between| between.strip_prefix("%}")?.strip_suffix("{%"));
    // `trimmed` strips each part and joins its lines,
    // so any other body gets a new msgid and loses its translations.
    // Django loads templates with universal newlines, which turns a lone `\r` into `\n`.
    let unchanged = body.is_some_and(|body| {
        body == body.trim_matches(is_space) && !body.contains(['\n', '\r']) && !body.contains("{%")
    });
    let edit = Edit::insertion(" trimmed", checker.source_end(name));
    checker
        .report_diagnostic(
            &UntrimmedBlocktranslate,
            checker.source_span(opener.content),
        )
        .set_fix(if unchanged {
            Fix::safe_edit(edit)
        } else {
            Fix::unsafe_edit(edit)
        });
}
