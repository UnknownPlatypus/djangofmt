use std::borrow::Cow;

use markup_fmt::ast::{JinjaBlock, JinjaTag, JinjaTagOrChildren, Node, NodeKind, Root};

use crate::Checker;
use crate::registry::{Rule, RuleCategory};
use crate::violation::{Violation, ViolationMetadata, derive_message_formats};

/// ## What it does
/// Checks for text, HTML and variables written after `{% extends %}` and outside every
/// `{% block %}`.
///
/// ## Why is this bad?
/// Once a template extends another, the parent decides what is output and the child only fills the
/// parent's blocks. Django and Jinja silently drop the text, HTML and variables around them, so
/// content that looks fine in the source never reaches the page.
///
/// An element wrapped around a `{% block %}` is dropped as well, and only the block is output.
/// A `{% blocktranslate %}` is not a `{% block %}`: its text is dropped, like the content of an
/// `{% if %}` that is outside every block.
///
/// Comments and template tags are not flagged, nor is the body of a tag that may output it
/// elsewhere, such as `{% macro %}`, `{% partialdef %}` or a project's own
/// `{% capture %}...{% endcapture %}`.
///
/// ## Example
/// ```html
/// {% extends "base.html" %}
/// <p>Welcome back!</p>
/// {% block content %}...{% endblock %}
/// ```
///
/// Use instead:
/// ```html
/// {% extends "base.html" %}
/// {% block content %}
///   <p>Welcome back!</p>
///   ...
/// {% endblock %}
/// ```
///
/// ## References
/// - [Django documentation: template inheritance](https://docs.djangoproject.com/en/stable/ref/templates/language/#template-inheritance)
/// - [Jinja documentation: child templates](https://jinja.palletsprojects.com/en/stable/templates/#child-template)
#[derive(Debug, PartialEq, Eq, ViolationMetadata)]
#[violation_metadata(stable_since = "NEXT_DJANGOFMT_VERSION")]
pub struct ContentOutsideBlock;

impl Violation for ContentOutsideBlock {
    const RULE: Rule = Rule::ContentOutsideBlock;
    const CATEGORY: RuleCategory = RuleCategory::Correctness;

    #[derive_message_formats]
    fn message(&self) -> Cow<'static, str> {
        "Content outside `{% block %}` is never rendered".into()
    }

    fn help(&self) -> Option<Cow<'static, str>> {
        Some("Move it into a `{% block %}` or the parent template, or remove it".into())
    }
}

pub fn check<'a>(checker: &Checker<'a>, root: &Root<'a>) {
    if are_inert(checker, &root.children) {
        return;
    }
    let mut nodes = root.children.iter();
    // What comes before the `{% extends %}` is output.
    // So is what follows one in a Jinja `{% if %}` that is false, hence only the root counts.
    if nodes.any(
        |node| matches!(&node.kind, NodeKind::JinjaTag(tag) if checker.tag_name(tag) == "extends"),
    ) {
        report_dropped(checker, nodes.as_slice());
    }
}

/// Whether `nodes` have no content to drop.
/// True for most templates that extend another, which spares them the [`Visitor`].
fn are_inert<'a>(checker: &Checker<'a>, nodes: &[Node<'a>]) -> bool {
    for node in nodes {
        match &node.kind {
            NodeKind::Comment(_) | NodeKind::JinjaComment(_) | NodeKind::JinjaTag(_) => {}
            NodeKind::Text(text) if text.raw.trim_ascii().is_empty() => {}
            NodeKind::JinjaBlock(block)
                if dropped_children(checker, block)
                    .all(|children| are_inert(checker, children)) => {}
            _ => return false,
        }
    }
    true
}

/// The children of a block that outputs its body where it stands, none for any other.
fn dropped_children<'n, 'a>(
    checker: &Checker<'a>,
    block: &'n JinjaBlock<'a, Node<'a>>,
) -> impl Iterator<Item = &'n [Node<'a>]> {
    let body: &[_] = match block.body.first() {
        Some(JinjaTagOrChildren::Tag(opener))
            if renders_in_place(checker, checker.tag_name(opener)) =>
        {
            &block.body
        }
        _ => &[],
    };
    body.iter().filter_map(|item| match item {
        JinjaTagOrChildren::Children(children) => Some(children.as_slice()),
        JinjaTagOrChildren::Tag(_) => None,
    })
}

#[cold]
fn report_dropped<'a>(checker: &Checker<'a>, nodes: &[Node<'a>]) {
    let mut visitor = Visitor {
        checker,
        dropped: Vec::new(),
        open: Vec::new(),
    };
    visitor.visit(nodes);
    for run in visitor.dropped.split(Option::is_none) {
        if let Some(&Some(content)) = run.first() {
            checker.report_diagnostic(&ContentOutsideBlock, checker.source_span(content));
        }
    }
}

struct Visitor<'c, 'a> {
    checker: &'c Checker<'a>,
    /// Content outside every block, with a `None` in place of each `{% block %}`.
    dropped: Vec<Option<&'a str>>,
    /// Names of the tags the parser left unpaired, with the length of `dropped` at each.
    open: Vec<(&'a str, usize)>,
}

impl<'a> Visitor<'_, 'a> {
    fn visit(&mut self, nodes: &[Node<'a>]) {
        for node in nodes {
            match &node.kind {
                NodeKind::Comment(_) | NodeKind::JinjaComment(_) => {}
                NodeKind::JinjaTag(tag) => self.visit_tag(tag),
                NodeKind::JinjaBlock(block) => self.visit_block(block),
                NodeKind::Element(element) => {
                    self.dropped.push(Some(element.tag_name));
                    self.visit(&element.children);
                }
                _ => self
                    .dropped
                    .extend(node.raw.trim().lines().next().map(Some)),
            }
        }
    }

    /// An end tag takes back the content since its opener, which captures it.
    fn visit_tag(&mut self, tag: &JinjaTag<'a>) {
        let name = self.checker.tag_name(tag);
        let Some(opener) = name.strip_prefix("end") else {
            if !tag.content.trim_ascii_end().ends_with('/') {
                self.open.push((name, self.dropped.len()));
            }
            return;
        };
        let is_opener = |&(open, _): &(&str, usize)| open == opener;
        // From the outermost: an inner one may have no body.
        if let Some(outermost) = self.open.iter().position(is_opener) {
            self.dropped.truncate(self.open[outermost].1);
        }
        if let Some(innermost) = self.open.iter().rposition(is_opener) {
            self.open.truncate(innermost);
        }
    }

    fn visit_block(&mut self, block: &JinjaBlock<'a, Node<'a>>) {
        if let Some(JinjaTagOrChildren::Tag(opener)) = block.body.first()
            && self.checker.tag_name(opener) == "block"
        {
            self.dropped.push(None);
        }
        for children in dropped_children(self.checker, block) {
            self.visit(children);
        }
    }
}

/// Whether a block outputs its body where it stands, so that an extending template drops it.
/// Any other may use it elsewhere, as `{% macro %}` does and a `custom-blocks` entry can.
fn renders_in_place(checker: &Checker<'_>, name: &str) -> bool {
    match name {
        "autoescape" | "filter" | "for" | "if" | "with" => true,
        "blocktrans" | "blocktranslate" | "cache" | "ifchanged" | "ifequal" | "ifnotequal"
        | "language" | "localize" | "localtime" | "spaceless" | "timezone" | "verbatim" => {
            checker.is_django()
        }
        "raw" | "trans" => !checker.is_django(),
        _ => false,
    }
}
