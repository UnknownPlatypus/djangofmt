//! Generate the attribute tables at `crates/djangofmt_lint/src/html_spec/generated.rs`
//! from markuplint's HTML spec, downloaded into `target/html-spec/` by `just html-spec`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;

use anyhow::{Context, Result, ensure};
use djangofmt::fs::relativize_path;
use serde_json::Value;

use crate::generate_all::{Args, apply};
use crate::root_dir;

/// The category of attributes every modern HTML element accepts.
const HTML_GLOBAL_ATTRS: &str = "#HTMLGlobalAttrs";

pub fn main(args: &Args) -> Result<()> {
    let package = root_dir().join("target").join("html-spec").join("package");
    let read = |name: &str| {
        let path = package.join(name);
        fs::read_to_string(&path).with_context(|| {
            let path = relativize_path(&path);
            format!("failed to read {path}, run `just html-spec`")
        })
    };
    let spec: Value = serde_json::from_str(&read("index.json")?)?;
    let manifest: Value = serde_json::from_str(&read("package.json")?)?;
    let version = manifest["version"]
        .as_str()
        .context("package.json has no version")?;
    let license = read("LICENSE")?;
    let copyright = license
        .lines()
        .find(|line| line.starts_with("Copyright"))
        .context("LICENSE has no copyright line")?;

    let mut source = Tables::resolve(&spec)?.render(version, copyright);
    source.push_str(&render_aria(&spec)?);
    let path = root_dir().join("crates/djangofmt_lint/src/html_spec/generated.rs");
    apply(args.mode, &path, &source)
}

#[derive(Default)]
struct Tables<'a> {
    /// Attribute to tag to its keywords on that element.
    attrs: BTreeMap<&'a str, BTreeMap<&'a str, Vec<&'a str>>>,
    /// Enum attributes in `#HTMLGlobalAttrs` and their keywords.
    globals: BTreeMap<&'a str, Vec<&'a str>>,
    /// Elements that take every `#HTMLGlobalAttrs` attribute.
    global_tags: BTreeSet<&'a str>,
}

impl<'a> Tables<'a> {
    fn resolve(spec: &'a Value) -> Result<Self> {
        let categories = spec["def"]["#globalAttrs"]
            .as_object()
            .context("no global attributes")?;
        let mut tables = Self::default();
        let html_globals = categories.get(HTML_GLOBAL_ATTRS).and_then(Value::as_object);
        for (name, attr) in html_globals.into_iter().flatten() {
            if let Some(keywords) = keywords(attr)? {
                tables.globals.insert(name, keywords);
                tables.attrs.entry(name).or_default();
            }
        }

        for element in spec["specs"].as_array().context("no element specs")? {
            let tag = element["name"]
                .as_str()
                .context("element spec without a name")?;
            // `svg:*` and `math:*`, which markup_fmt can't tell apart from HTML elements.
            if tag.contains(':') {
                continue;
            }
            let mut element_attrs = BTreeMap::new();
            for (category, selection) in element["globalAttrs"].as_object().into_iter().flatten() {
                let whole_category = selection.as_bool() == Some(true);
                if whole_category && category == HTML_GLOBAL_ATTRS {
                    tables.global_tags.insert(tag);
                    continue;
                }
                let definitions = categories.get(category).and_then(Value::as_object);
                for (name, attr) in definitions.into_iter().flatten() {
                    let listed = selection
                        .as_array()
                        .is_some_and(|names| names.iter().any(|n| n.as_str() == Some(name)));
                    if whole_category || listed {
                        element_attrs.insert(name.as_str(), keywords(attr)?);
                    }
                }
            }
            for (name, attr) in element["attributes"].as_object().into_iter().flatten() {
                // An entry without a `type` (docs or applicability condition) keeps the global enum.
                if attr.get("type").is_none() {
                    continue;
                }
                // `http-equiv` is extensible via WHATWG pragma extensions (e.g. `content-language`).
                if tag == "meta" && name == "http-equiv" {
                    continue;
                }
                element_attrs.insert(name.as_str(), keywords(attr)?);
            }
            for (name, keywords) in element_attrs {
                let Some(keywords) = keywords else {
                    ensure!(
                        !tables.global_tags.contains(tag) || !tables.globals.contains_key(name),
                        "`<{tag} {name}>` replaces a global enum with another type"
                    );
                    continue;
                };
                tables.attrs.entry(name).or_default().insert(tag, keywords);
            }
        }
        Ok(tables)
    }

    fn render(&self, version: &str, copyright: &str) -> String {
        let mut statics: BTreeMap<String, &[&'a str]> = BTreeMap::new();
        let mut rows = String::new();
        for (name, tags) in &self.attrs {
            let global_keywords = self.globals.get(name);
            let mut all_keywords = global_keywords.into_iter().chain(tags.values());
            let shared = tags.len() > 1
                && all_keywords
                    .next()
                    .is_none_or(|first| all_keywords.all(|kw| kw == first));
            let global = global_keywords.map_or_else(
                || "None".to_owned(),
                |keywords| {
                    let static_name = const_name(name);
                    statics.insert(static_name.clone(), keywords);
                    format!("Some({static_name})")
                },
            );
            let elements: Vec<_> = tags
                .iter()
                .map(|(tag, keywords)| {
                    let static_name = if shared {
                        const_name(name)
                    } else {
                        const_name(&format!("{tag}_{name}"))
                    };
                    statics.insert(static_name.clone(), keywords);
                    format!("({tag:?}, {static_name})")
                })
                .collect();
            let _ = writeln!(
                rows,
                "Attr {{ name: {name:?}, elements: &[{}], global: {global} }},",
                elements.join(", ")
            );
        }

        let mut output = format!(
            "//! Enumerated and ARIA attributes from `@markuplint/html-spec` {version}.\n\
             //! Generated by `just html-spec`, do not edit.\n\
             //!\n\
             //! {copyright}, MIT License.\n\n\
             use super::{{AriaAttr, Attr}};\n\n\
             pub static ATTRS: &[Attr] = &[{rows}];\n\n\
             pub static HTML_GLOBAL_ATTR_TAGS: &[&str] = &{:?};\n\n",
            self.global_tags.iter().collect::<Vec<_>>()
        );
        for (name, keywords) in &statics {
            let _ = writeln!(output, "pub static {name}: &[&str] = &{keywords:?};");
        }
        output
    }
}

/// The `ARIA_ATTRS` table, from every ARIA version, and the `ARIA_TAGS` elements which take them.
fn render_aria(spec: &Value) -> Result<String> {
    let mut attrs: BTreeMap<&str, (BTreeSet<&str>, bool)> = BTreeMap::new();
    for version in spec["def"]["#aria"]
        .as_object()
        .context("no ARIA versions")?
        .values()
    {
        let list = |key: &str| {
            version[key]
                .as_array()
                .with_context(|| format!("no ARIA {key}"))
        };
        for role in [list("roles")?, list("graphicsRoles")?, list("dpubRoles")?]
            .into_iter()
            .flatten()
        {
            // Abstract roles only structure the specification, authors must not use them.
            if role["isAbstract"].as_bool() == Some(true) {
                continue;
            }
            let (roles, is_list) = attrs.entry("role").or_default();
            roles.insert(role["name"].as_str().context("ARIA role without a name")?);
            *is_list = true;
        }
        for prop in list("props")? {
            let name = prop["name"].as_str().context("ARIA prop without a name")?;
            let kind = prop["value"]
                .as_str()
                .context("ARIA prop without a value")?;
            let (keywords, is_list) = attrs.entry(name).or_default();
            // `enum` leaves out booleans and the values only some roles take.
            let described = prop["valueDescriptions"].as_object().into_iter().flatten();
            keywords.extend(
                described
                    .map(|(keyword, _)| keyword.as_str())
                    .chain(
                        prop["enum"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str),
                    )
                    // Combinations of a list, such as `additions text`.
                    .filter(|keyword| !keyword.contains(' ')),
            );
            *is_list = kind == "token list";
            let free_form = matches!(
                kind,
                "string" | "integer" | "number" | "ID reference" | "ID reference list"
            );
            ensure!(
                keywords.is_empty() == free_form,
                "`{name}` is a {kind} with the keywords {keywords:?}"
            );
        }
    }

    let tags: BTreeSet<_> = spec["specs"]
        .as_array()
        .context("no element specs")?
        .iter()
        .filter(|element| element["globalAttrs"]["#ARIAAttrs"].as_bool() == Some(true))
        .filter_map(|element| element["name"].as_str())
        // SVG and MathML elements are named `svg:*` and `mml:*`.
        .map(|name| name.rsplit_once(':').map_or(name, |(_, tag)| tag))
        .collect();

    let mut output = "\npub static ARIA_ATTRS: &[AriaAttr] = &[".to_owned();
    for (name, (keywords, list)) in &attrs {
        let keywords: Vec<_> = keywords.iter().collect();
        let _ = writeln!(
            output,
            "AriaAttr {{ name: {name:?}, keywords: &{keywords:?}, list: {list} }},"
        );
    }
    let tags: Vec<_> = tags.iter().collect();
    let _ = writeln!(output, "];\n\npub static ARIA_TAGS: &[&str] = &{tags:?};");
    Ok(output)
}

fn const_name(name: &str) -> String {
    name.to_ascii_uppercase().replace(['-', ':'], "_")
}

/// The keywords of `attr`, when it is a fixed enum (not a union or conditional type array).
fn keywords(attr: &Value) -> Result<Option<Vec<&str>>> {
    let ty = &attr["type"];
    let Some(values) = ty["enum"].as_array() else {
        return Ok(None);
    };
    let mut values = values
        .iter()
        .map(|value| value.as_str().context("enum value is not a string"))
        .collect::<Result<Vec<_>>>()?;
    values.sort_by_key(|value| value.to_ascii_lowercase());
    // The lint matches keywords untrimmed and ASCII case-insensitively,
    // which a case-sensitive enum only agrees with when it lists every case, like `<ol type>`.
    ensure!(
        ty["disallowToSurroundBySpaces"].as_bool() != Some(false),
        "{values:?} allows surrounding spaces"
    );
    let lists = |value: String| values.contains(&value.as_str());
    ensure!(
        values.iter().all(|value| lists(value.to_ascii_lowercase())),
        "{values:?} has a keyword without its lowercase form"
    );
    ensure!(
        ty["caseInsensitive"].as_bool() != Some(false)
            || values.iter().all(|value| lists(value.to_ascii_uppercase())),
        "{values:?} is case-sensitive"
    );
    Ok(Some(values))
}
