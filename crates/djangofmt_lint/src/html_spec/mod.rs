//! Attribute value constraints from the HTML specification.

use std::cmp::Ordering;

mod generated;

use generated::{ATTRS, HTML_GLOBAL_ATTR_TAGS, NAME_BITS_BY_LEN};

/// One attribute's keywords, per element and on every element taking the HTML global attributes.
struct Attr {
    name: &'static str,
    /// Sorted by tag.
    elements: &'static [(&'static str, &'static [&'static str])],
    global: Option<&'static [&'static str]>,
}

/// The keywords `attr` accepts on `tag`, when the spec restricts it to a fixed set.
#[must_use]
pub fn keywords(tag: &str, attr: &str) -> Option<&'static [&'static str]> {
    let &[first, second, ..] = attr.as_bytes() else {
        return None;
    };
    // Every attribute of a template is looked up and nearly all miss: reject them on the bit the
    // generator set for each name. ASCII case only changes bit 5, which the mask drops.
    let bits = NAME_BITS_BY_LEN.get(attr.len())?;
    if (bits >> ((first ^ second) & 31)) & 1 == 1 {
        search(tag, attr)
    } else {
        None
    }
}

/// Out of line, so the rejection above stays free of the registers this search saves.
#[cold]
fn search(tag: &str, attr: &str) -> Option<&'static [&'static str]> {
    let index = ATTRS
        .binary_search_by(|entry| cmp_name(entry.name, attr))
        .ok()?;
    let entry = &ATTRS[index];
    if let Ok(index) = entry
        .elements
        .binary_search_by(|&(key, _)| cmp_name(key, tag))
    {
        return Some(entry.elements[index].1);
    }
    entry.global.filter(|_| {
        HTML_GLOBAL_ATTR_TAGS
            .binary_search_by(|key| cmp_name(key, tag))
            .is_ok()
    })
}

/// Whether `value` is one of `keywords`, which HTML matches ASCII case-insensitively.
#[must_use]
pub fn is_keyword(keywords: &[&str], value: &str) -> bool {
    keywords
        .iter()
        .any(|keyword| keyword.eq_ignore_ascii_case(value))
}

/// Order a lowercase table `key` against a tag or attribute `name`, whose case HTML ignores.
fn cmp_name(key: &str, name: &str) -> Ordering {
    key.bytes()
        .cmp(name.bytes().map(|byte| byte.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::{ATTRS, keywords};

    /// A name whose bit the generator did not set would silently never be checked.
    #[test]
    fn every_attribute_is_found_whatever_its_case() {
        for entry in ATTRS {
            let tag = entry.elements.first().map_or("div", |&(tag, _)| tag);
            let name = entry.name.to_ascii_uppercase();
            assert!(keywords(tag, &name).is_some(), "`{name}` on `<{tag}>`");
        }
    }
}
