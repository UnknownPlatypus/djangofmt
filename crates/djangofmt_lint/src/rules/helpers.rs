use std::iter;
use std::slice;
use std::sync::LazyLock;

use djangofmt_syntax::CommentDelimiters;
use markup_fmt::ast::{Attribute, JinjaTagOrChildren, NativeAttribute};
use memchr::memmem::Finder;
use smallvec::{SmallVec, smallvec};

use crate::{Checker, LintContext};

/// Returns true if the value contains Jinja/Django template markers.
///
/// Values with `{{`, `{%` or `{#` are dynamic and should be skipped by most rules.
#[inline]
pub fn contains_interpolation(value: &str) -> bool {
    value.contains("{{") || value.contains("{%") || value.contains("{#")
}

/// The names in the `{% TAG NAME %}` tags of `raw`, read without the parser: Django also parses
/// the tags in text it leaves unread, such as a `<script>` body or an HTML comment.
pub fn tag_names_in_text<'s>(raw: &'s str, tag: &str) -> impl Iterator<Item = &'s str> {
    /// Built once: these bodies are often short, and a per-call searcher costs more than the scan.
    static OPENING: LazyLock<Finder<'static>> = LazyLock::new(|| Finder::new(b"{%"));

    OPENING.find_iter(raw.as_bytes()).filter_map(move |start| {
        let content = &raw[start + 2..];
        // Locating `%}` is the costly half, so drop the other tags first.
        if !content
            .trim_start_matches(['+', '-'])
            .trim_start()
            .starts_with(tag)
        {
            return None;
        }
        name_from_tag_content(content.split("%}").next()?, tag)
    })
}

/// `{% TAG NAME %}`: one whitespace pass yields the tag (token 0) then the name (token 1).
/// Strip `{%-`/`{%+` markers first; otherwise they become a leading token and shift the name.
pub fn name_from_tag_content<'s>(content: &'s str, tag: &str) -> Option<&'s str> {
    let mut tokens = content
        .trim_start_matches(['+', '-'])
        .split_ascii_whitespace();
    if tokens.next() != Some(tag) {
        return None;
    }
    tokens.next()
}

/// A [django-cotton](https://django-cotton.com) component (`<c-button>`), whose attributes and
/// content are the component's API rather than HTML. Cotton only compiles Django templates.
pub fn is_cotton_component(checker: &Checker<'_>, tag_name: &str) -> bool {
    checker.is_django() && tag_name.starts_with("c-")
}

/// The candidate `input` was likely meant to be, when one is close enough to name.
pub fn closest_match<'c>(
    input: &str,
    candidates: impl IntoIterator<Item = &'c str>,
) -> Option<&'c str> {
    candidates
        .into_iter()
        .map(|candidate| (strsim::levenshtein(input, candidate), candidate))
        // A third of the longer spelling,
        // so a suggestion stays a plausible misspelling rather than a rewrite of every character.
        .filter(|&(distance, candidate)| {
            let longest = input.chars().count().max(candidate.chars().count());
            distance <= (longest / 3).max(1) && distance < longest
        })
        .min_by_key(|&(distance, _)| distance)
        .map(|(_, candidate)| candidate)
}

/// Yields each `srcset` candidate URL.
///
/// `srcset` holds a comma-separated list of candidates, each `<url> <descriptor>`
/// (e.g. `a.png 1x, b.png 2x`); the URL is the first whitespace-delimited token of
/// each candidate.
pub fn srcset_candidates(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .filter_map(|candidate| candidate.split_ascii_whitespace().next())
}

/// Returns true if `attrs` declares a native HTML attribute named `name` (case-insensitive).
pub fn declares_native_attr(attrs: &[Attribute<'_>], name: &str) -> bool {
    native_attrs(attrs).any(|native| native.name.eq_ignore_ascii_case(name))
}

/// Returns true if `attrs` may render attributes the source doesn't show: a templated name such as
/// `{{ attrs }}`, or a tag such as `{% include "attrs.html" %}`, in any `{% if %}` branch too.
pub fn has_attr_spread(attrs: &[Attribute<'_>]) -> bool {
    attrs.iter().any(|attr| match attr {
        Attribute::Native(native) => contains_interpolation(native.name),
        Attribute::JinjaTag(_) => true,
        Attribute::JinjaBlock(block) => block.body.iter().any(|item| match item {
            JinjaTagOrChildren::Children(children) => has_attr_spread(children),
            JinjaTagOrChildren::Tag(_) => false,
        }),
        _ => false,
    })
}

/// Yields every native HTML attribute in `attrs`, in source order, descending into each branch
/// of a Jinja `{% if %}…{% endif %}` block.
///
/// Jinja `Tag` items yield nothing; we don't peek inside other tag bodies.
pub fn native_attrs<'a, 's>(
    attrs: &'a [Attribute<'s>],
) -> impl Iterator<Item = &'a NativeAttribute<'s>> {
    // Attribute lists left to walk, innermost last.
    let mut stack: SmallVec<[slice::Iter<'a, Attribute<'s>>; 4]> = smallvec![attrs.iter()];
    iter::from_fn(move || {
        loop {
            let Some(attr) = stack.last_mut()?.next() else {
                stack.pop();
                continue;
            };
            match attr {
                Attribute::Native(native) => return Some(native),
                // Reversed, so that the branches come out in source order.
                Attribute::JinjaBlock(block) => {
                    stack.extend(block.body.iter().rev().filter_map(|item| match item {
                        JinjaTagOrChildren::Children(children) => Some(children.iter()),
                        JinjaTagOrChildren::Tag(_) => None,
                    }));
                }
                _ => {}
            }
        }
    })
}

/// The whole comment around `comment_body`, delimiters included.
/// An unterminated comment runs to the end of the source.
pub fn enclosing_comment<'s>(
    context: &LintContext<'s>,
    delimiters: CommentDelimiters,
    comment_body: &str,
) -> &'s str {
    let source = context.source();
    let start = context.source_offset(comment_body) - delimiters.open.len();
    let end = context.source_end(comment_body) + delimiters.close.len();
    &source[start..end.min(source.len())]
}
