use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::meta::ParseNestedMeta;
use syn::{Attribute, DeriveInput, Error, Lit, LitStr, Meta};

pub fn derive(input: DeriveInput) -> syn::Result<TokenStream> {
    let docs = collect_docs(&input.attrs);
    if docs.trim().is_empty() {
        return Err(Error::new_spanned(
            &input.ident,
            "missing `///` doc comment: it becomes the rule's docs page",
        ));
    }
    check_docs(&input.attrs)?;
    let Some(group) = collect_rule_group(&input.attrs)? else {
        return Err(Error::new_spanned(
            &input,
            "missing required `#[violation_metadata(stable_since = \"…\")]` \
             (or `preview_since` / `deprecated_since` / `removed_since`)",
        ));
    };
    let name = input.ident;
    let (impl_generics, ty_generics, where_clause) = &input.generics.split_for_impl();

    // Anchor `file!()` / `line!()` at the struct ident's span so the compiler resolves them to
    // the struct's source location instead of the `#[derive(ViolationMetadata)]` attribute line.
    let span = name.span();
    let file_expr = quote_spanned! { span => file!() };
    let line_expr = quote_spanned! { span => line!() };

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics crate::ViolationMetadata for #name #ty_generics #where_clause {
            fn explain() -> &'static str {
                #docs
            }

            fn group() -> crate::registry::RuleGroup {
                crate::registry::#group
            }

            fn file() -> &'static str {
                #file_expr
            }

            fn line() -> u32 {
                #line_expr
            }
        }
    })
}

/// Parse the `#[violation_metadata(stable_since = "…")]` helper attribute into a `RuleGroup::Variant` expression.
///
/// Errors if more than one lifecycle key is present so a typo like
/// `(stable_since = "…", preview_since = "…")` can't silently pick whichever key the parser visited last.
fn collect_rule_group(attrs: &[Attribute]) -> syn::Result<Option<TokenStream>> {
    let mut group = None;
    for attr in attrs {
        if !attr.path().is_ident("violation_metadata") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            let constructor: fn(&LitStr) -> TokenStream = if meta.path.is_ident("stable_since") {
                |lit| quote! { RuleGroup::Stable { since: #lit } }
            } else if meta.path.is_ident("preview_since") {
                |lit| quote! { RuleGroup::Preview { since: #lit } }
            } else if meta.path.is_ident("deprecated_since") {
                |lit| quote! { RuleGroup::Deprecated { since: #lit } }
            } else if meta.path.is_ident("removed_since") {
                |lit| quote! { RuleGroup::Removed { since: #lit } }
            } else {
                return Err(meta.error("unknown `violation_metadata` option"));
            };
            if group.is_some() {
                return Err(meta.error(
                    "duplicate lifecycle key; expected exactly one of \
                     `stable_since`, `preview_since`, `deprecated_since`, `removed_since`",
                ));
            }
            let lit = parse_version(&meta)?;
            group = Some(constructor(&lit));
            Ok(())
        })?;
    }
    Ok(group)
}

/// Accept a dotted numeric version (e.g. `"0.2.5"`) or the `NEXT_DJANGOFMT_VERSION` placeholder,
/// which release tooling rewrites at tag time. Reject everything else — in particular a leading
/// `v` prefix or stray letters that would later trip the docs URL builder.
fn parse_version(meta: &ParseNestedMeta) -> syn::Result<LitStr> {
    let lit: LitStr = meta.value()?.parse()?;
    let value = lit.value();
    let is_placeholder = value == "NEXT_DJANGOFMT_VERSION";
    let mut parts = value.split('.');
    let is_numeric_semver = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(major), Some(minor), Some(patch), None) => [major, minor, patch]
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
        _ => false,
    };
    if is_numeric_semver && is_unreleased(&value) {
        Err(Error::new_spanned(
            &lit,
            format!(
                "`{value}` is not released yet: use `NEXT_DJANGOFMT_VERSION`, which `release.sh` \
                 rewrites to the release version"
            ),
        ))
    } else if is_placeholder || is_numeric_semver {
        Ok(lit)
    } else {
        Err(Error::new_spanned(
            &lit,
            format!(
                "unrecognized version `{value}` (expected `MAJOR.MINOR.PATCH` or `NEXT_DJANGOFMT_VERSION`)"
            ),
        ))
    }
}

/// Whether `version` is newer than the crate being compiled.
fn is_unreleased(version: &str) -> bool {
    let parse = |version: &str| -> Vec<u64> {
        version
            .split('.')
            .filter_map(|part| part.parse().ok())
            .collect()
    };
    std::env::var("CARGO_PKG_VERSION").is_ok_and(|current| parse(version) > parse(&current))
}

const SECTIONS: [&str; 6] = [
    "## What it does",
    "## Why is this bad?",
    "## Example",
    "## Fix safety",
    "## Options",
    "## References",
];
const REQUIRED_SECTIONS: usize = 3;
const DOC_WIDTH: usize = 100;

/// Hold the docs page to the template of `RedundantTypeAttr`.
fn check_docs(attrs: &[Attribute]) -> syn::Result<()> {
    let lines: Vec<(String, &LitStr)> = attrs
        .iter()
        .filter_map(doc_attr_lit)
        .map(|lit| {
            let value = lit.value();
            (value.strip_prefix(' ').unwrap_or(&value).to_owned(), lit)
        })
        .collect();
    let Some((_, first)) = lines.first() else {
        return Ok(());
    };
    let mut in_fence = false;
    let mut next_section = 0;
    for (index, (line, lit)) in lines.iter().enumerate() {
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if line.starts_with('#') {
            let Some(position) = SECTIONS[next_section..].iter().position(|s| s == line) else {
                return Err(Error::new_spanned(
                    lit,
                    format!(
                        "expected one of {:?} here, in that order",
                        &SECTIONS[next_section..]
                    ),
                ));
            };
            if position > 0 && next_section < REQUIRED_SECTIONS {
                return Err(Error::new_spanned(
                    lit,
                    format!("missing `{}` before this section", SECTIONS[next_section]),
                ));
            }
            next_section += position + 1;
            if next_section == 1 {
                check_what_it_does(&lines[index + 1..], lit)?;
            }
            continue;
        }
        check_fill(
            line,
            lines.get(index + 1).map(|(next, _)| next.as_str()),
            lit,
        )?;
    }
    if next_section < REQUIRED_SECTIONS {
        return Err(Error::new_spanned(
            first,
            format!("missing `{}` section", SECTIONS[next_section]),
        ));
    }
    Ok(())
}

fn check_what_it_does(body: &[(String, &LitStr)], heading: &LitStr) -> syn::Result<()> {
    let sentence = body
        .iter()
        .map(|(line, _)| line.as_str())
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let one_sentence = sentence.ends_with('.')
        && !sentence
            .replace("e.g.", "")
            .replace("i.e.", "")
            .trim_end_matches('.')
            .contains(". ");
    if sentence.starts_with("Checks for") && one_sentence {
        Ok(())
    } else {
        Err(Error::new_spanned(
            heading,
            "`## What it does` is one sentence starting with \"Checks for\"",
        ))
    }
}

/// A prose line ends after punctuation, or once the next word no longer fits `DOC_WIDTH`.
/// An inline code span counts as one word, so it is never split across lines.
fn check_fill(line: &str, next: Option<&str>, lit: &LitStr) -> syn::Result<()> {
    let Some(next_word) = next.map(first_word).filter(|word| !word.is_empty()) else {
        return Ok(());
    };
    let starts_block = |text: &str| text.starts_with(['-', '#', '|']) || text.starts_with("```");
    if line.is_empty()
        || line.ends_with(['.', ',', ':', ';', '?', '!'])
        || next.is_some_and(starts_block)
        || line.starts_with('|')
    {
        return Ok(());
    }
    let width = "/// ".len() + line.chars().count() + 1 + next_word.chars().count();
    if width <= DOC_WIDTH {
        return Err(Error::new_spanned(
            lit,
            format!(
                "{next_word:?} fits on this line: fill doc lines to column {DOC_WIDTH}, \
                 or end them after punctuation"
            ),
        ));
    }
    Ok(())
}

fn first_word(text: &str) -> &str {
    let text = text.trim_start();
    let mut in_code = false;
    let end = text
        .find(|c: char| {
            in_code ^= c == '`';
            c.is_whitespace() && !in_code
        })
        .unwrap_or(text.len());
    &text[..end]
}

pub fn collect_docs(attrs: &[Attribute]) -> String {
    let mut out = String::new();
    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        let Some(lit) = doc_attr_lit(attr) else {
            continue;
        };
        let value = lit.value();
        let line = value.strip_prefix(' ').unwrap_or(&value);
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn doc_attr_lit(attr: &Attribute) -> Option<&LitStr> {
    let Meta::NameValue(nv) = &attr.meta else {
        return None;
    };
    if !nv.path.is_ident("doc") {
        return None;
    }
    let syn::Expr::Lit(syn::ExprLit {
        lit: Lit::Str(lit), ..
    }) = &nv.value
    else {
        return None;
    };
    Some(lit)
}
