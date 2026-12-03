//! Attribute value constraints from the HTML specification.

use std::cmp::Ordering;

mod generated;

pub use generated::FORM_METHOD;
use generated::{ATTRS, HTML_GLOBAL_ATTR_TAGS};

/// One attribute's keywords, per element and on every element taking the HTML global attributes.
struct Attr {
    name: &'static str,
    elements: &'static [(&'static str, &'static [&'static str])],
    global: Option<&'static [&'static str]>,
}

/// The keywords `attr` accepts on `tag`, when the spec restricts it to a fixed set.
/// HTML ignores the ASCII case of both names.
#[inline]
#[must_use]
pub fn keywords(tag: &str, attr: &str) -> Option<&'static [&'static str]> {
    let row = NAMES.get(attr.len().wrapping_sub(2))?;
    let index = row[slot(attr.as_bytes())];
    ATTRS.get(usize::from(index))?.keywords(tag, attr)
}

impl Attr {
    /// Out of line, so rejecting a name stays a single load.
    #[cold]
    fn keywords(&self, tag: &str, name: &str) -> Option<&'static [&'static str]> {
        if !name.eq_ignore_ascii_case(self.name) {
            return None;
        }
        let on_tag = |&&(key, _): &&(&str, _)| tag.eq_ignore_ascii_case(key);
        if let Some(&(_, keywords)) = self.elements.iter().find(on_tag) {
            return Some(keywords);
        }
        self.global.filter(|_| {
            HTML_GLOBAL_ATTR_TAGS
                .binary_search_by(|key| cmp_name(key, tag))
                .is_ok()
        })
    }
}

/// The index in `ATTRS` of each attribute, by the length of its name from 2 bytes and its slot.
/// Most names land on an `EMPTY` slot, rejected in one load: a filled slot only names a candidate.
static NAMES: [[u8; 32]; 32] = {
    let mut names = [[EMPTY; 32]; 32];
    // A `u8` like the slots, so more attributes than they can index overflow and fail the build.
    let mut index: u8 = 0;
    while (index as usize) < ATTRS.len() {
        let name = ATTRS[index as usize].name.as_bytes();
        let entry = &mut names[name.len() - 2][slot(name)];
        assert!(
            *entry == EMPTY,
            "two attribute names of one length share a slot, mix other bytes"
        );
        *entry = index;
        index += 1;
    }
    names
};

/// Past the end of `ATTRS`, so looking it up there finds nothing.
const EMPTY: u8 = u8::MAX;

/// Mix the first two bytes of `name`.
/// ASCII case only changes bit 5 of a letter, which the mask drops.
const fn slot(name: &[u8]) -> usize {
    ((name[0] ^ name[1]) & 31) as usize
}

/// Whether `value` is one of `keywords`, which HTML matches ASCII case-insensitively.
#[must_use]
pub fn is_keyword(keywords: &[&str], value: &str) -> bool {
    keywords
        .iter()
        .any(|keyword| value.eq_ignore_ascii_case(keyword))
}

/// Order a lowercase table `key` against a tag `name`, whose case HTML ignores.
fn cmp_name(key: &str, name: &str) -> Ordering {
    key.bytes()
        .cmp(name.bytes().map(|byte| byte.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::{ATTRS, Attr, keywords};

    /// A tag `attr` takes keywords on.
    fn tag_of(attr: &Attr) -> &'static str {
        attr.elements.first().map_or("div", |&(tag, _)| tag)
    }

    #[test]
    fn every_attribute_is_found_whatever_its_case() {
        for attr in ATTRS {
            let tag = tag_of(attr);
            for name in [attr.name.to_owned(), attr.name.to_ascii_uppercase()] {
                assert!(keywords(tag, &name).is_some(), "`{name}` on `<{tag}>`");
            }
        }
    }

    /// Another name can land on an attribute's slot, which must not make it that attribute.
    #[test]
    fn a_name_sharing_a_slot_is_not_the_attribute() {
        for attr in ATTRS {
            for position in 0..attr.name.len() {
                let mut other = attr.name.to_owned();
                other.replace_range(position..=position, "_");
                assert!(keywords(tag_of(attr), &other).is_none(), "`{other}`");
            }
        }
    }
}
