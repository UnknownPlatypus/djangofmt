//! Attribute constraints from the HTML and ARIA specifications.

mod generated;

use generated::{ARIA_ATTRS, ARIA_TAGS, ATTRS, HTML_GLOBAL_ATTR_TAGS};
pub use generated::{FORM_METHOD, TH_SCOPE};

/// One attribute's keywords, per element and on every element taking the HTML global attributes.
pub struct Attr {
    name: &'static str,
    elements: &'static [(&'static str, &'static [&'static str])],
    global: Option<&'static [&'static str]>,
}

/// Candidate attribute entry for `attr` in one table load; verify it with [`Attr::keywords`].
#[inline]
#[must_use]
pub fn candidate(attr: &str) -> Option<&'static Attr> {
    let row = ATTR_INDICES.get(attr.len().wrapping_sub(MIN_NAME_LEN))?;
    ATTRS.get(usize::from(row[slot(attr.as_bytes())]))
}

impl Attr {
    /// The keywords this attribute accepts on `tag`, once `name` matches ASCII case-insensitively.
    #[must_use]
    pub fn keywords(&self, tag: &str, name: &str) -> Option<&'static [&'static str]> {
        if !name.eq_ignore_ascii_case(self.name) {
            return None;
        }
        let on_tag = |key: &&str| tag.eq_ignore_ascii_case(key);
        if let Some(&(_, keywords)) = self.elements.iter().find(|(key, _)| on_tag(key)) {
            return Some(keywords);
        }
        self.global
            .filter(|_| HTML_GLOBAL_ATTR_TAGS.iter().any(on_tag))
    }
}

/// Shortest and longest attribute names in `ATTRS`; shorter names like `id` bail without a load.
const MIN_NAME_LEN: usize = 3;
const MAX_NAME_LEN: usize = 24;
const SLOTS: usize = 32;

/// The index in `ATTRS` of each attribute, by its name length from `MIN_NAME_LEN` and its slot.
/// Most names land on an `EMPTY` slot, rejected in one load: a filled slot only names a candidate.
static ATTR_INDICES: [[u8; SLOTS]; MAX_NAME_LEN - MIN_NAME_LEN + 1] = {
    let mut table = [[EMPTY; SLOTS]; MAX_NAME_LEN - MIN_NAME_LEN + 1];
    // A `u8` like the slots, so more attributes than they can index overflow and fail the build.
    let mut index: u8 = 0;
    while (index as usize) < ATTRS.len() {
        let name = ATTRS[index as usize].name.as_bytes();
        let entry = &mut table[name.len() - MIN_NAME_LEN][slot(name)];
        assert!(
            *entry == EMPTY,
            "two attribute names of one length share a slot, mix other bytes"
        );
        *entry = index;
        index += 1;
    }
    table
};

/// Past the end of `ATTRS`, so looking it up there finds nothing.
const EMPTY: u8 = u8::MAX;

/// Mix the first and third bytes of `name`.
/// ASCII case only changes bit 5 of a letter, which the mask drops.
const fn slot(name: &[u8]) -> usize {
    ((name[0] ^ name[2]) as usize) & (SLOTS - 1)
}

/// `role` or one `aria-*` attribute, which every element in `ARIA_TAGS` takes.
pub struct AriaAttr {
    name: &'static str,
    /// Empty when the value is free-form.
    pub keywords: &'static [&'static str],
    /// Whether the value is a space-separated list of keywords.
    list: bool,
}

/// The prefix of every ARIA state and property.
pub const ARIA_PREFIX: &str = "aria-";

/// Whether ARIA defines what `attr` means: it is `role` or takes the prefix reserved for ARIA.
#[inline]
#[must_use]
pub fn is_aria(attr: &str) -> bool {
    // Two bytes reject nearly every other attribute.
    match attr.as_bytes() {
        [_, b'o' | b'O', _, _] => attr.eq_ignore_ascii_case("role"),
        [_, b'r' | b'R', _, _, b'-', ..] => {
            attr[..ARIA_PREFIX.len()].eq_ignore_ascii_case(ARIA_PREFIX)
        }
        _ => false,
    }
}

/// The ARIA definition of `attr`, matched ASCII case-insensitively.
#[must_use]
pub fn aria_attr(attr: &str) -> Option<&'static AriaAttr> {
    // The table is sorted and lowercase, like nearly every attribute in a template.
    let any_case = |_| {
        ARIA_ATTRS
            .iter()
            .find(|aria| aria.name.eq_ignore_ascii_case(attr))
    };
    ARIA_ATTRS
        .binary_search_by_key(&attr, |aria| aria.name)
        .map_or_else(any_case, |index| ARIA_ATTRS.get(index))
}

/// Whether ARIA applies to `tag`: a custom element or component gives its attributes their meaning.
#[must_use]
pub fn takes_aria(tag: &str) -> bool {
    is_keyword(ARIA_TAGS, tag)
}

/// The name of every attribute ARIA defines.
pub fn aria_names() -> impl Iterator<Item = &'static str> {
    ARIA_ATTRS.iter().map(|aria| aria.name)
}

impl AriaAttr {
    /// The words of `value` which are not keywords.
    /// A free-form attribute and an empty value, which stands for the default, have none.
    pub fn invalid_keywords<'v>(&self, value: &'v str) -> impl Iterator<Item = &'v str> {
        // Most values are a single keyword, which needs no splitting.
        let words = if self.keywords.is_empty() || self.is_keyword(value) {
            ""
        } else {
            value
        };
        words
            .split(|c: char| self.list && c.is_ascii_whitespace())
            .filter(|word| !word.is_empty() && !self.is_keyword(word))
    }

    fn is_keyword(&self, word: &str) -> bool {
        self.keywords.binary_search(&word).is_ok() || is_keyword(self.keywords, word)
    }
}

/// Whether `value` is one of `keywords`, which HTML matches ASCII case-insensitively.
#[must_use]
pub fn is_keyword(keywords: &[&str], value: &str) -> bool {
    keywords
        .iter()
        .any(|keyword| value.eq_ignore_ascii_case(keyword))
}

#[cfg(test)]
mod tests {
    use super::{ATTRS, candidate};

    fn keywords(tag: &str, attr: &str) -> Option<&'static [&'static str]> {
        candidate(attr)?.keywords(tag, attr)
    }

    #[test]
    fn only_the_named_attribute_is_found_whatever_its_case() {
        for attr in ATTRS {
            let tag = attr.elements.first().map_or("div", |&(tag, _)| tag);
            let upper = attr.name.to_ascii_uppercase();
            assert!(keywords(tag, &upper).is_some(), "`{upper}` on `<{tag}>`");
            // Mixed case flips bit 5 on only one byte, exercising the case-folding mask in `slot`.
            let mut mixed = attr.name.to_owned();
            mixed[..1].make_ascii_uppercase();
            assert!(keywords(tag, &mixed).is_some(), "`{mixed}` on `<{tag}>`");
            // Same length and hashed bytes (0 and 2), so the same slot, which must not match.
            let other = format!("{}_{}", &attr.name[..1], &attr.name[2..]);
            assert!(keywords(tag, &other).is_none(), "`{other}`");
        }
    }
}
