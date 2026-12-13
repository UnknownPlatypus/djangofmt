mod generated;

use generated::{ATTRS, HTML_GLOBAL_ATTR_TAGS};
pub use generated::{FORM_METHOD, TH_SCOPE};

struct Attr {
    name: &'static str,
    elements: &'static [(&'static str, &'static [&'static str])],
    global: Option<&'static [&'static str]>,
}

/// The keywords `attr` accepts on `tag`, both matched ASCII case-insensitively.
#[inline]
#[must_use]
pub fn keywords(tag: &str, attr: &str) -> Option<&'static [&'static str]> {
    let row = ATTR_INDICES.get(attr.len().wrapping_sub(MIN_NAME_LEN))?;
    ATTRS
        .get(usize::from(row[slot(attr.as_bytes())]))?
        .keywords(tag, attr)
}

impl Attr {
    #[inline(never)]
    fn keywords(&self, tag: &str, name: &str) -> Option<&'static [&'static str]> {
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

const MIN_NAME_LEN: usize = 3;
const MAX_NAME_LEN: usize = 24;
const SLOTS: usize = 32;

static ATTR_INDICES: [[u8; SLOTS]; MAX_NAME_LEN - MIN_NAME_LEN + 1] = {
    assert!(
        ATTRS.len() <= EMPTY as usize,
        "`ATTRS` outgrew the `u8` slots, widen the slot type"
    );
    assert!(
        SLOTS <= ASCII_CASE_BIT as usize,
        "the `slot` mask must drop the ASCII case bit to stay case-insensitive"
    );
    let mut table = [[EMPTY; SLOTS]; MAX_NAME_LEN - MIN_NAME_LEN + 1];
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

const EMPTY: u8 = u8::MAX;

const ASCII_CASE_BIT: u8 = 0x20;

const fn slot(name: &[u8]) -> usize {
    ((name[0] ^ name[2]) as usize) & (SLOTS - 1)
}

#[must_use]
pub fn is_keyword(keywords: &[&str], value: &str) -> bool {
    keywords
        .iter()
        .any(|keyword| value.eq_ignore_ascii_case(keyword))
}

#[cfg(test)]
mod tests {
    use super::{ATTRS, keywords};

    #[test]
    fn only_the_named_attribute_is_found_whatever_its_case() {
        for attr in ATTRS {
            let tag = attr.elements.first().map_or("div", |&(tag, _)| tag);
            let upper = attr.name.to_ascii_uppercase();
            assert!(keywords(tag, &upper).is_some(), "`{upper}` on `<{tag}>`");
            let mut mixed = attr.name.to_owned();
            mixed[..1].make_ascii_uppercase();
            assert!(keywords(tag, &mixed).is_some(), "`{mixed}` on `<{tag}>`");
            let other = format!("{}_{}", &attr.name[..1], &attr.name[2..]);
            assert!(keywords(tag, &other).is_none(), "`{other}`");
        }
    }
}
