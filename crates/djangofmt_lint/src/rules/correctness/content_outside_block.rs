use std::borrow::Cow;

use markup_fmt::ast::{JinjaTag, JinjaTagOrChildren, Node, NodeKind, Root};
use smallvec::SmallVec;

use crate::Checker;
use crate::registry::{Rule, RuleCategory};
use crate::rules::correctness::duplicate_block_name::block_names_in_text;
use crate::rules::helpers::tag_openings;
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
/// elsewhere, such as `{% macro %}`, `{% partialdef %}` or a project's own block tags.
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
    let mut nodes = root.children.iter();
    // What comes before the `{% extends %}` is output.
    // So is what follows one in a Jinja `{% if %}` that is false, hence only the root counts.
    if nodes.any(
        |node| matches!(&node.kind, NodeKind::JinjaTag(tag) if checker.tag_name(tag) == "extends"),
    ) {
        Visitor {
            checker,
            unpaired: SmallVec::new(),
            captured_until: 0,
            reported: false,
        }
        .visit(nodes.as_slice());
    }
}

struct Visitor<'c, 'a> {
    checker: &'c Checker<'a>,
    /// Tags the parser left unpaired, whose end tag is only searched once content follows.
    unpaired: SmallVec<[&'a str; 8]>,
    /// Source offset of the last end tag found for an unpaired tag.
    captured_until: usize,
    /// Whether the content since the last `{% block %}` has its diagnostic.
    reported: bool,
}

impl<'a> Visitor<'_, 'a> {
    fn visit(&mut self, nodes: &[Node<'a>]) {
        for node in nodes {
            let content = match &node.kind {
                NodeKind::Comment(_) | NodeKind::JinjaComment(_) => continue,
                NodeKind::JinjaTag(tag) => {
                    self.unpaired.push(tag.content);
                    continue;
                }
                NodeKind::JinjaBlock(block) => {
                    self.visit_block(&block.body);
                    continue;
                }
                NodeKind::Element(element) => element.tag_name,
                _ => node.raw.trim(),
            };
            if !content.is_empty() {
                self.visit_content(node, content);
            }
        }
    }

    /// Report `content`, which stands for `node`, unless a tag captures it.
    #[cold]
    fn visit_content(&mut self, node: &Node<'a>, content: &str) {
        for opener in self.unpaired.drain(..) {
            if self.checker.source_offset(opener) > self.captured_until
                && let Some(end) = closing_tag_offset(self.checker, opener)
            {
                self.captured_until = end;
            }
        }
        if self.checker.source_offset(content) < self.captured_until {
            return;
        }
        if !self.reported {
            let first_line = content.lines().next().unwrap_or(content);
            self.checker
                .report_diagnostic(&ContentOutsideBlock, self.checker.source_span(first_line));
        }
        // A `{% block %}` in an element ends the run too.
        self.reported = block_names_in_text(node.raw).next().is_none();
    }

    fn visit_block(&mut self, body: &[JinjaTagOrChildren<'a, Node<'a>>]) {
        let Some(JinjaTagOrChildren::Tag(opener)) = body.first() else {
            return;
        };
        let name = self.checker.tag_name(opener);
        if name == "block" {
            self.reported = false;
        } else if renders_in_place(self.checker, name) {
            for item in body {
                if let JinjaTagOrChildren::Children(children) = item {
                    self.visit(children);
                }
            }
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

/// The source offset of the `{% endx %}` closing the `{% x %}` tag of this content, if any.
fn closing_tag_offset<'a>(checker: &Checker<'a>, opener: &'a str) -> Option<usize> {
    let name_of = |content| checker.tag_name(&JinjaTag { content, start: 0 });
    let name = name_of(opener);
    let mut depth = 1u32;
    let mut end = None;
    for rest in tag_openings(&checker.context().source()[checker.source_end(opener)..]) {
        let Some((content, _)) = rest.split_once("%}") else {
            break;
        };
        let other = name_of(content);
        if other == name {
            depth += 1;
        } else if other.strip_prefix("end") == Some(name) {
            depth -= 1;
            end = Some(checker.source_offset(content));
            if depth == 0 {
                return end;
            }
        }
    }
    // A tag usable with and without a body leaves the count unbalanced, so the last end tag stands.
    // Not for Jinja's `{% set x = 1 %}`, which has no body.
    end.filter(|_| name != "set")
}
