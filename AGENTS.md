## Conventions

- Adding or porting a lint rule: follow `.agents/skills/add-lint-rule/SKILL.md` end to end.
- Babysitting a PR to green (conflicts, failing CI jobs, review threads, CodSpeed, ecosystem check): follow `.agents/skills/babysit-pr/SKILL.md`.
- Reuse before writing: std and the existing helpers (`rules/helpers.rs`) over a hand-rolled copy. A value two places need gets one owner the other reads, never a comment asking to keep them in sync.
- Fix a bug where it lives: an upstream bug (markup_fmt, malva, the HTML spec data) gets an upstream fix or issue, and a bug left by an earlier fix gets that fix reworked, never an override, flag or special case on top.
- One concern per branch, cut from `main`: an unrelated fix found on the way gets its own branch and PR.
- Commit titles are plain and descriptive; the `type(scope):` prefix belongs to the PR title, which becomes the squash commit and the changelog entry (`pr-title.yml` checks it). A single-commit branch is squash-merged under its commit's title instead, so that commit carries the prefix.
- PR descriptions and every thread comment or reply: write like a busy maintainer, in short plain sentences. A PR description is at most two sentences on what changes and why, plus a `Closes #N`/`References #N` line when there is one. When the PR changes formatter output or lint diagnostics, show it with one small block: a `diff` of a template before/after formatting, or a snippet with the diagnostic it raises. Use one bullet per change only when the PR makes several unrelated changes, and add no headings, follow-up steps, or recap of the diff. A review reply answers the question or names the fix in one short sentence.
- Pass PR and comment bodies to `gh` with `--body-file -` and a `<<'EOF'` heredoc, with backticks left unescaped.
- Keep commit descriptions minimal or empty — write a body only when explicitly asked, or when a skill documents otherwise (e.g. `add-lint-rule`).
- These conventions are the ones no check enforces. When a correction repeats one that a check could decide, add the check in the same change and delete the convention.

## Commands

`just pre-mr-check` runs every check before a merge; `just` lists the other recipes. Review snapshot mismatches with `uv run --only-dev cargo insta review`.

## `markup_fmt`

The HTML/Jinja2 parser and formatter that provides the AST, pinned to a git rev of the `UnknownPlatypus/markup_fmt` fork in the root `Cargo.toml`. Fixes to it go in a local checkout of the fork as two branches: one on top of `django/baseline`, which djangofmt then pins, and a cherry-pick of the same commits on top of `g-plane/main` for the upstream PR.

To test an unpushed fork commit, point the workspace dependency at `{ path = "../markup_fmt/markup_fmt" }`: `[patch]` cannot resolve an unpushed rev. Restore the `{ git, rev }` line and `Cargo.lock` before committing.
