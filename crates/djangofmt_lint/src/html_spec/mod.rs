//! Attribute value constraints from the HTML specification.

use std::cmp::Ordering;
use std::iter;

mod generated;

pub use generated::FORM_METHOD;
use generated::{ATTRS, HTML_GLOBAL_ATTR_TAGS};

/// One attribute's keywords, per element and on every element taking the HTML global attributes.
pub struct Attr {
    name: &'static str,
    elements: &'static [(&'static str, &'static [&'static str])],
    global: Option<&'static [&'static str]>,
}

impl Attr {
    /// The attribute called `name`, whose ASCII case HTML ignores.
    #[inline]
    #[must_use]
    pub fn from_name(name: &str) -> Option<&'static Self> {
        let row = NAMES.get(name.len().wrapping_sub(2))?;
        let index = row[slot(name.as_bytes())];
        ATTRS.get(usize::from(index))?.confirm(name)
    }

    /// Out of line, so rejecting a name stays a single load.
    #[cold]
    fn confirm(&'static self, name: &str) -> Option<&'static Self> {
        is_ignoring_case(name, self.name).then_some(self)
    }

    /// The keywords the attribute accepts on `tag`, when the spec restricts it to a fixed set.
    #[must_use]
    pub fn keywords(&self, tag: &str) -> Option<&'static [&'static str]> {
        let on_tag = |&&(key, _): &&(&str, _)| is_ignoring_case(tag, key);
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
        .any(|keyword| is_ignoring_case(value, keyword))
}

/// Whether `name` is `lowercase` in any ASCII case.
/// A plain loop beats `eq_ignore_ascii_case` on names this short, as that one works in chunks.
#[inline]
fn is_ignoring_case(name: &str, lowercase: &str) -> bool {
    name.len() == lowercase.len()
        && iter::zip(name.bytes(), lowercase.bytes())
            .all(|(byte, lower)| byte.to_ascii_lowercase() == lower)
}

/// Order a lowercase table `key` against a tag `name`, whose case HTML ignores.
fn cmp_name(key: &str, name: &str) -> Ordering {
    key.bytes()
        .cmp(name.bytes().map(|byte| byte.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::{ATTRS, Attr};

    #[test]
    fn every_attribute_is_found_whatever_its_case() {
        for attr in ATTRS {
            for name in [attr.name.to_owned(), attr.name.to_ascii_uppercase()] {
                assert!(Attr::from_name(&name).is_some_and(|found| ptr::eq(found, attr)));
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
                assert!(Attr::from_name(&other).is_none(), "`{other}`");
            }
        }
    }
}
