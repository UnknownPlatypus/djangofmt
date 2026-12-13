---
name: add-lint-rule
description: Add or port a djangofmt_lint rule end to end, from scoping to the single landing commit. Use when adding or porting a lint rule.
---

# Add Lint Rule

## Before starting

Pin down the rule's **full scope**, *every* distinct check it must perform, before writing code. A rule that maps to a spec but implements only its obvious half ships broken.

- **Rule maps to a spec or accessibility technique?** Treat that source's **test procedure** as the checklist and implement every step of it. WCAG technique H63, for instance, is two checks: every `<th>` has a `scope` *and* every `scope` value is one of `row`/`col`/`rowgroup`/`colgroup`; a rule that only checks presence is half a rule. Cross-check how established linters (axe-core, Nu HTML Checker, eslint-plugin-jsx-a11y) cover the same concern to surface dimensions you'd otherwise miss, and keep concerns *they* split into separate rules separate (scope-on-a-non-`<th>` is its own rule, not part of this one).
- **Rule ported from another linter?** Its tests and issue tracker hold the edge cases that bit real users.

Both porting research and grounding fixtures in real code have exact mechanics: see **[research.md](research.md)**.

## Step 1: Write the rule

Create `crates/djangofmt_lint/src/rules/{category}/{rule_name}.rs`, modelled on `complexity/redundant_type_attr.rs`. The `ViolationMetadata` derive and `#[derive_message_formats]` reject a doc comment, version or message that breaks the template, so let their errors guide the layout.

### Category and lifecycle

Pick the `RuleCategory` by what the rule catches, the way ruff sorts its `UP` rules and clippy its `msrv` lints: a deprecated tag, filter or library goes in `suspicious`, a redundant argument or attribute in `complexity`, an older spelling Django still supports in `style`. Put a rule in `pedantic` when it is noisy on real templates and has no safe fix, unless it catches something important; measure noise with `just ecosystem-check-lint-dev` before deciding.

Use `stable_since` for clear, low-false-positive rules, `preview_since` while a new or heuristic rule is validated against real templates. A new rule sets it to `NEXT_DJANGOFMT_VERSION`, never a released version copied from another rule: `release.sh` rewrites only the placeholder.

### Doc comment

The struct's `///` comment is the rule's docs page. Write it for the template author: **what** the rule flags and why, never **how** the implementation detects it. Detection mechanics (path matching, gates, skip conditions) live in the code; in the docs they are noise that goes stale.

- `## Why is this bad?`: declarative and plain, in the third person ("`eval()` is insecure as it enables arbitrary code execution").
- `## Fix safety`: only when the fix is unsafe or conditionally unsafe; one short paragraph on what makes it unsafe (see `suspicious/use_https.rs`).
- `## Options`: bullets of dotted option paths only. Document the option itself on its field in `pyproject.rs`, never in the rule.
- `## References`: primary sources only (WHATWG/W3C specs, MDN, framework docs, CWE/OWASP). A cross-reference to another linter's rule belongs in the PR description.

### Diagnostic

`message()` names the problem in a phrase that echoes the rule name; `help()` is one imperative clause naming the action. A fix that preserves runtime semantics is a `Fix::safe_edit`, one that can change what the page does a `Fix::unsafe_edit`.

**More than one failure mode?** Keep it one rule and store the modes as an inner enum on the struct; `message()` and `help()` `match` on it (`accessibility/missing_title.rs`).

### Check function

The signature follows the AST node and the `visit_*` hook in `checker.rs` that dispatches it: attribute rules take `(checker, attr, element)` from `visit_native_attribute`, element rules `(checker, element)` from `visit_element`, Jinja block rules `(checker, block)` from `visit_opener`, single-tag rules `(checker, tag)` from their tag's arm in `visit_jinja_tag`, and `{{ }}` rules `(checker, interpolation)` from `visit_jinja_interpolation`.

- **Report the narrowest span that names the problem**: `checker.source_span(value)` for a bad value, `source_span(attr.name)` for a bad attribute, `source_span(element.tag_name)` when the element itself is at fault.
- **Match HTML case-insensitively**: tag names, attribute names and enumerated values alike.
- **Keep the per-node path light**: reject on bytes first (`content.contains("static")`), then move the rest into a `#[cold]` function, since LLVM saves the registers a body needs before its first early return. `djangofmt_syntax::dtl::bits()` and `filter_expression()` run regexes. Measure with `just bench-rs`.
- Deleting a whole attribute is `delete_attr_fix` from `fix/edits.rs`.

### Version-gated rules

A rule that only applies from the Django release that deprecated the old spelling or introduced the new one gates on the target version in the checker, next to `is_rule_enabled`, as ruff gates on `target-version`; the rule never sees the version (`suspicious/deprecated_static_library.rs`):

```rust
"load"
    if self.is_rule_enabled(Rule::DeprecatedStaticLibrary)
        && self.is_django()
        && self
            .target_version()
            .is_some_and(|version| version >= DjangoVersion::new(2, 1)) =>
```

- With no known target version the rule stays silent: nothing says the newer spelling is available.
- A rule reads `checker.target_version()` itself only when the version changes what it reports or fixes.
- Say so in the docstring and list `lint.target-version` under `## Options`. Cover the Jinja half with a `.valid.jinja` fixture.

## Step 2: Register and wire it

Add `pub mod {rule_name};` to the category's `mod.rs`, an entry to `define_rules!` in `registry.rs`, and a call in the matching `visit_*` hook of `checker.rs` gated by `is_rule_enabled(Rule::MyRule)`. Several rules keyed off the same tag: see **[checker-gating.md](checker-gating.md)**.

## Step 3: Fixtures

Create `crates/djangofmt_lint/tests/check/{rule_name}/` with `{rule_name}.invalid.html` and `{rule_name}.valid.html` (`.jinja` runs under the Jinja profile).

- **invalid**: only cases that must produce diagnostics, grouped under HTML comments (`<!-- Case-insensitive tag name -->`).
- **valid**: the obvious correct usage; interpolated values (`{{ var }}`, `{% if %}`), missing and empty attributes; look-alike elements that must not trigger (`<div method="put">` for a form-only rule); and every false positive and rejected "extend the rule to X" request from the upstream tracker, each with its `Regression:` comment from **[research.md](research.md)**.

Adapt every issue-derived and Sourcegraph case from research.md, keeping its citation comment.

## Step 4: Accept and read the snapshots

```bash
uv run --only-dev cargo insta test --accept -p djangofmt_lint
```

Read every diagnostic in every snapshot: each span underlines the offending value rather than the whole element, and the fixed source is markup you would have written by hand, whitespace intact, surrounding tags untouched.

## Step 5: Smoke-test against real templates

`just ecosystem-check-lint-dev` diffs the debug build against the installed `djangofmt` over the ecosystem repos with every rule selected, preview included, so each reported diagnostic is the new rule's. Any large template project works too: `cargo run -p djangofmt -- check --select {rule-slug} [--preview] path/to/templates`. Each diagnostic is either a true positive or a legitimate pattern that moves into the valid fixture with the rule taught to skip it. Done when every remaining diagnostic is a true positive.

## Step 6: Pre-merge check and proofread the rendered docs

Get `just pre-mr-check` green, then open the rule's page (`docs/rules/{rule-slug}.md`) on the site `just docs-dev` serves: both example fences rendered, every reference link resolving, and the prose reading as the template author will see it.

## Step 7: Commit as a single commit

A new rule lands as **one** commit on a branch; squash review follow-ups into it before pushing.

**Title**: ``feat(lint): Add `{rule-slug}` lint rule``, e.g. ``feat(lint): Add `javascript-url` lint rule``.

**Body**: the rule's docstring verbatim, `///` prefix stripped, headings, prose and code fences exactly as in the source. It duplicates the doc comment on purpose: the body is what reviewers and `git log` readers see.

## Reference rules

- Rule without fix: `correctness/invalid_attr_value.rs`
- Full-technique rule (WCAG H63), multi-variant with per-variant spans: `pedantic/table_header_missing_scope.rs`
- Jinja-block rule with fix: `correctness/untrimmed_blocktranslate.rs`
- Version-gated `{{ }}` rule on `filter_expression()`: `complexity/redundant_json_script_id.rs`
