use markup_fmt::Language;
use markup_fmt::ast::{
    Attribute, Element, JinjaBlock, JinjaInterpolation, JinjaTag, JinjaTagOrChildren,
    NativeAttribute, Node, NodeKind, Root,
};
use markup_fmt::parser::parse_jinja_tag_name;
use miette::SourceSpan;
use smallvec::SmallVec;

use crate::django_version::DjangoVersion;
use crate::fix::Edit;
use crate::lint_context::{DiagnosticGuard, LintContext};
use crate::registry::Rule;
use crate::rule_set::RuleSet;
use crate::rules;
use crate::violation::Violation;
use djangofmt_syntax::dtl;
use djangofmt_syntax::{CommentDelimiters, HTML_COMMENT, TEMPLATE_COMMENT};

/// The bodies around the node being visited, restored when the visitor leaves one.
#[derive(Debug, Clone, Copy)]
struct Scope {
    /// Inside a Jinja `{% raw %}` body, where template tags are literal text.
    raw: bool,
    /// Inside a body that `untranslated-text` leaves alone, or the rule is off.
    untranslatable: bool,
    /// Inside a `{% filter %}` body.
    filter: bool,
}

/// Runs the AST rules from a visitor over the `markup_fmt` tree.
#[derive(Debug)]
pub struct Checker<'a> {
    context: &'a LintContext<'a>,
    /// Block names collected during the traversal.
    /// Inline-backed: templates rarely exceed a handful of blocks, so the common case never allocates.
    block_names: SmallVec<[&'a str; 8]>,
    scope: Scope,
    /// The edit loading `i18n`, until a `{% load i18n %}` is visited.
    i18n_load: Option<Edit>,
}

impl<'a> Checker<'a> {
    #[must_use]
    pub const fn new(context: &'a LintContext<'a>) -> Self {
        Self {
            context,
            block_names: SmallVec::new_const(),
            scope: Scope {
                raw: false,
                untranslatable: !(context.is_rule_enabled(Rule::UntranslatedText)
                    && matches!(context.language(), Language::Django)),
                filter: false,
            },
            i18n_load: None,
        }
    }

    /// Borrow the underlying [`LintContext`].
    #[must_use]
    pub const fn context(&self) -> &'a LintContext<'a> {
        self.context
    }

    /// Whether the source is parsed as a Django template rather than a Jinja one.
    #[must_use]
    pub const fn is_django(&self) -> bool {
        matches!(self.context.language(), Language::Django)
    }

    /// The Django version the templates target, [`None`] when it is neither set nor inferred;
    /// no version-gated rule can fire without one.
    #[must_use]
    pub const fn target_version(&self) -> Option<DjangoVersion> {
        self.context.settings().target_version
    }

    /// Block names recorded during the traversal, borrowed from the source.
    #[must_use]
    pub fn block_names(&self) -> &[&'a str] {
        &self.block_names
    }

    /// The edit loading `i18n`, for a fix that adds a translation tag where it is not loaded yet.
    #[must_use]
    pub const fn i18n_load(&self) -> Option<&Edit> {
        self.i18n_load.as_ref()
    }

    /// Whether the node sits in a `{% filter %}` body, which reaches a filter before the browser.
    #[must_use]
    pub const fn in_filter(&self) -> bool {
        self.scope.filter
    }

    /// Compute the byte offset of a string slice within the source.
    ///
    /// This is used to convert AST `raw` slices into [`SourceSpan`] offsets.
    ///
    /// # Panics
    ///
    /// Panics if `slice` is not fully contained within the source.
    #[must_use]
    pub fn source_offset(&self, slice: &str) -> usize {
        self.context.source_offset(slice)
    }

    /// The byte offset just past `slice` within the source.
    ///
    /// # Panics
    ///
    /// Panics if `slice` is not fully contained within the source.
    #[must_use]
    pub fn source_end(&self, slice: &str) -> usize {
        self.context.source_end(slice)
    }

    /// The span of `slice` within the source.
    ///
    /// # Panics
    ///
    /// Panics if `slice` is not fully contained within the source.
    #[must_use]
    pub fn source_span(&self, slice: &str) -> SourceSpan {
        self.context.source_span(slice)
    }

    /// Returns whether the given rule should be checked.
    #[must_use]
    #[inline]
    pub const fn is_rule_enabled(&self, rule: Rule) -> bool {
        self.context.is_rule_enabled(rule)
    }

    /// Report a diagnostic for a rule the caller has already gated on
    /// [`Self::is_rule_enabled`]. Returns a guard whose Drop pushes the
    /// diagnostic into the underlying context.
    pub fn report_diagnostic<V: Violation>(
        &self,
        violation: &V,
        span: SourceSpan,
    ) -> DiagnosticGuard<'_, 'a> {
        self.context.report_diagnostic(violation, span)
    }

    /// Visit the root of the AST and run all lint rules.
    pub fn visit_root(&mut self, root: &Root<'a>) {
        if self.is_rule_enabled(Rule::MissingDoctype) {
            rules::style::missing_doctype::check(self, root);
        }

        if !self.scope.untranslatable {
            self.i18n_load = Some(rules::pedantic::untranslated_text::load_i18n_edit(
                self, root,
            ));
        }

        self.visit_children(&root.children);

        // Cross-node finalize: now that every `{% block %}` has been recorded, flag duplicates.
        if self.is_rule_enabled(Rule::DuplicateBlockName) {
            rules::correctness::duplicate_block_name::check(self);
        }
    }

    fn visit_children(&mut self, children: &[Node<'a>]) {
        if self.scope.untranslatable {
            for child in children {
                self.visit_node(child);
            }
            return;
        }
        for sentence in children.chunk_by(rules::pedantic::untranslated_text::is_same_sentence) {
            rules::pedantic::untranslated_text::check_text(self, sentence);
            for child in sentence {
                self.visit_node(child);
            }
        }
    }

    fn visit_node(&mut self, node: &Node<'a>) {
        match &node.kind {
            NodeKind::Element(element) => self.visit_element(element),
            NodeKind::JinjaBlock(block) => self.visit_jinja_block(block),
            NodeKind::JinjaTag(tag) => self.visit_jinja_tag(tag, self.tag_name(tag)),
            NodeKind::Comment(comment) => {
                self.visit_comment(HTML_COMMENT, comment.raw);
                self.record_text_block_names(comment.raw);
            }
            NodeKind::JinjaComment(comment) => self.visit_comment(TEMPLATE_COMMENT, comment.raw),
            NodeKind::JinjaInterpolation(interpolation) => {
                self.visit_jinja_interpolation(interpolation);
            }
            _ => {}
        }
    }

    /// Only node-position `{{ }}` reaches here: in an attribute value it stays part of the
    /// value string.
    fn visit_jinja_interpolation(&self, interpolation: &JinjaInterpolation<'_>) {
        if self.is_rule_enabled(Rule::RedundantJsonScriptId)
            && self.is_django()
            && self
                .target_version()
                .is_some_and(|version| version >= DjangoVersion::new(4, 1))
        {
            rules::complexity::redundant_json_script_id::check(self, interpolation);
        }
    }

    fn visit_comment(&self, delimiters: CommentDelimiters, body: &str) {
        if self.is_rule_enabled(Rule::DeprecatedIgnore) {
            rules::suspicious::deprecated_ignore::check(self, delimiters, body);
        }
    }

    /// Django names a tag by its first bit; Jinja strips whitespace-control markers first.
    #[must_use]
    pub fn tag_name(&self, tag: &JinjaTag<'a>) -> &'a str {
        if self.is_django() {
            dtl::tag_name(tag.content)
        } else {
            jinja_tag_name(tag, self.context.language())
        }
    }

    /// The caller reads `name`, so a block's opener shares it with the block rules.
    fn visit_jinja_tag(&mut self, tag: &JinjaTag<'a>, name: &'a str) {
        if self.scope.raw {
            return;
        }
        match name {
            "block" => {
                if self.is_rule_enabled(Rule::DuplicateBlockName)
                    && let Some(name) =
                        rules::correctness::duplicate_block_name::block_name_from_content(
                            tag.content,
                        )
                {
                    self.block_names.push(name);
                }
            }
            "include" => {
                // Same-file detection needs the linted file's path (absent in e.g. the WASM playground).
                if let Some(path) = self.context.path()
                    && self.is_rule_enabled(Rule::SameFilePartialInclude)
                {
                    rules::style::same_file_partial_include::check(self, tag, path);
                }
            }
            "load" => {
                if self.is_rule_enabled(Rule::DeprecatedStaticLibrary)
                    && self.is_django()
                    && self
                        .target_version()
                        .is_some_and(|version| version >= DjangoVersion::new(2, 1))
                {
                    rules::suspicious::deprecated_static_library::check(self, tag);
                }
                if self.i18n_load.is_some() && rules::pedantic::untranslated_text::loads_i18n(tag) {
                    self.i18n_load = None;
                }
            }
            _ => {}
        }
    }

    fn visit_element(&mut self, element: &Element<'a>) {
        if self.is_rule_enabled(Rule::DuplicateAttr) {
            rules::suspicious::duplicate_attr::check(self, element);
        }

        if self.is_rule_enabled(Rule::EmptyTagPair) {
            rules::pedantic::empty_tag_pair::check(self, element);
        }

        if element.tag_name.eq_ignore_ascii_case("img") {
            if self.is_rule_enabled(Rule::MissingImgAlt) {
                rules::accessibility::missing_img_alt::check(self, element);
            }
            if self.is_rule_enabled(Rule::MissingImgDimensions) {
                rules::pedantic::missing_img_dimensions::check(self, element);
            }
        } else if element.tag_name.eq_ignore_ascii_case("html") {
            if self.is_rule_enabled(Rule::MissingHtmlLang) {
                rules::accessibility::missing_html_lang::check(self, element);
            }
            if self.is_rule_enabled(Rule::MissingTitle) {
                rules::accessibility::missing_title::check_html(self, element);
            }
        } else if element.tag_name.eq_ignore_ascii_case("head")
            && self.is_rule_enabled(Rule::MissingTitle)
        {
            rules::accessibility::missing_title::check(self, element);
        } else if element.tag_name.eq_ignore_ascii_case("th")
            && self.is_rule_enabled(Rule::TableHeaderMissingScope)
        {
            rules::pedantic::table_header_missing_scope::check(self, element);
        }

        for attr in &element.attrs {
            self.visit_attribute(attr, element);
        }

        // The parser keeps these bodies as raw text, but Django still reads the tags in them.
        let is_raw_text = ["script", "style", "pre", "textarea"]
            .iter()
            .any(|tag| element.tag_name.eq_ignore_ascii_case(tag));

        let outer = self.scope;
        self.scope.untranslatable = outer.untranslatable
            || is_raw_text
            || rules::pedantic::untranslated_text::is_code_element(element.tag_name);
        self.visit_children(&element.children);
        self.scope = outer;

        if is_raw_text {
            for child in &element.children {
                if let NodeKind::Text(text) = &child.kind {
                    self.record_text_block_names(text.raw);
                }
            }
        }
    }

    fn visit_attribute(&mut self, attr: &Attribute<'a>, element: &Element<'a>) {
        match attr {
            Attribute::Native(native) => self.visit_native_attribute(native, element),
            Attribute::JinjaBlock(block) => self.visit_jinja_attr_block(block, element),
            Attribute::JinjaTag(tag) => self.visit_jinja_tag(tag, self.tag_name(tag)),
            _ => {}
        }
    }

    fn visit_native_attribute(&self, attr: &NativeAttribute<'a>, element: &Element<'a>) {
        if self.context.settings().rules == RuleSet::empty() {
            return;
        }
        if attr.value.is_none() {
            return;
        }
        // `class` and `id` dominate real templates and overlap no other attribute rule.
        if attr.name.eq_ignore_ascii_case("class") {
            if self.is_rule_enabled(Rule::EmptyAttrValue) {
                rules::style::empty_attr_value::check(self, attr, element);
            }
            if self.is_rule_enabled(Rule::UnsortedTailwindClasses) {
                rules::pedantic::unsorted_tailwind_classes::check(self, attr);
            }
            return;
        }
        if attr.name.eq_ignore_ascii_case("id") {
            if self.is_rule_enabled(Rule::EmptyAttrValue) {
                rules::style::empty_attr_value::check(self, attr, element);
            }
            return;
        }

        if self.is_rule_enabled(Rule::InvalidAttrValue) {
            rules::correctness::invalid_attr_value::check(self, attr, element);
        }

        if self.is_rule_enabled(Rule::RedundantTypeAttr) {
            rules::complexity::redundant_type_attr::check(self, attr, element);
        }

        if self.is_rule_enabled(Rule::DjangoStaticUrl) {
            rules::suspicious::django_static_url::check(self, attr, element);
        }

        if self.is_rule_enabled(Rule::DjangoUrlPattern) {
            rules::suspicious::django_url_pattern::check(self, attr, element);
        }

        if self.is_rule_enabled(Rule::JavascriptUrl) {
            rules::suspicious::javascript_url::check(self, attr, element);
        }

        if self.is_rule_enabled(Rule::UseHttps) {
            rules::suspicious::use_https::check(self, attr);
        }

        if !self.scope.untranslatable {
            rules::pedantic::untranslated_text::check_attr(self, attr, element);
        }

        if element.tag_name.eq_ignore_ascii_case("form") {
            if self.is_rule_enabled(Rule::UppercaseFormMethod) {
                rules::style::uppercase_form_method::check(self, attr);
            }
            if self.is_rule_enabled(Rule::FormActionWhitespace) {
                rules::style::form_action_whitespace::check(self, attr);
            }
        }
    }

    fn visit_jinja_block(&mut self, block: &JinjaBlock<'a, Node<'a>>) {
        let outer = self.scope;
        self.visit_opener(block);
        for item in &block.body {
            if let JinjaTagOrChildren::Children(children) = item {
                self.visit_children(children);
            }
        }
        self.scope = outer;
    }

    /// Shared by both block visitors, which differ only in how they visit children.
    fn visit_opener<T>(&mut self, block: &JinjaBlock<'a, T>) {
        let Some(JinjaTagOrChildren::Tag(opener)) = block.body.first() else {
            return;
        };
        let name = self.tag_name(opener);
        self.visit_jinja_tag(opener, name);
        if self.scope.raw {
            return;
        }
        let is_blocktranslate = matches!(name, "blocktranslate" | "blocktrans");
        if is_blocktranslate && self.is_rule_enabled(Rule::UntrimmedBlocktranslate) {
            rules::correctness::untrimmed_blocktranslate::check(self, opener, name);
        }
        if self.is_rule_enabled(Rule::EndblockLabel) {
            rules::style::endblock_label::check(self, block, name);
        }
        if !self.scope.untranslatable {
            // The parser keeps the last three as text, and Django reads no tag in them.
            self.scope.untranslatable =
                is_blocktranslate || matches!(name, "comment" | "verbatim" | "cotton:verbatim");
            self.scope.filter |= name == "filter";
        }
        // Django has no `raw` tag; only Jinja parses one into a block.
        self.scope.raw = !self.is_django() && name == "raw";
    }

    fn record_text_block_names(&mut self, raw: &'a str) {
        if !self.scope.raw && self.is_rule_enabled(Rule::DuplicateBlockName) {
            self.block_names
                .extend(rules::correctness::duplicate_block_name::block_names_in_text(raw));
        }
    }

    fn visit_jinja_attr_block(
        &mut self,
        block: &JinjaBlock<'a, Attribute<'a>>,
        element: &Element<'a>,
    ) {
        let outer = self.scope;
        self.visit_opener(block);
        for item in &block.body {
            if let JinjaTagOrChildren::Children(children) = item {
                for child in children {
                    self.visit_attribute(child, element);
                }
            }
        }
        self.scope = outer;
    }
}

/// `parse_jinja_tag_name` on bytes: the name is the run of `[A-Za-z0-9_]` past the
/// whitespace-control markers and the whitespace. The fork decodes non-ASCII whitespace.
fn jinja_tag_name<'s>(tag: &JinjaTag<'s>, language: Language) -> &'s str {
    let rest = tag
        .content
        .trim_start_matches(['+', '-'])
        .trim_ascii_start();
    match rest.bytes().next() {
        // `\x0B` and the non-ASCII code points are the whitespace ASCII trimming leaves behind.
        Some(b) if b == b'\x0B' || b >= 0x80 => parse_jinja_tag_name(tag, language),
        _ => {
            let end = rest
                .bytes()
                .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
                .unwrap_or(rest.len());
            &rest[..end]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jinja_tag_name_matches_the_parser() {
        for content in [
            "- if x -",
            "+for",
            " raw ",
            "",
            "set-x",
            "\u{a0}set",
            "\x0Bset",
            "é",
        ] {
            let tag = JinjaTag { content, start: 0 };
            assert_eq!(
                jinja_tag_name(&tag, Language::Jinja),
                parse_jinja_tag_name(&tag, Language::Jinja),
                "{content:?}"
            );
        }
    }
}
