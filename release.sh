#!/usr/bin/env bash

set -e

if [[ ! "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
	echo "Please provide a tag."
	echo "Usage: ./release.sh v[X.Y.Z]"
	exit 1
fi

branch=$(git rev-parse --abbrev-ref HEAD)
if [ "$branch" != "main" ]; then
	echo "Releases must be cut from the 'main' branch (currently on '$branch')."
	exit 1
fi

# The release commit takes every change to a tracked file, so none may predate the script.
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
	echo "Tracked files have uncommitted changes, commit or stash them first."
	exit 1
fi

if git rev-parse -q --verify "refs/tags/$1" >/dev/null; then
	echo "Tag $1 already exists."
	exit 1
fi

git fetch -q origin main
if [ "$(git rev-parse HEAD)" != "$(git rev-parse origin/main)" ]; then
	echo "Local 'main' is not at 'origin/main', pull or push first."
	exit 1
fi

echo "Preparing $1..."
# update the version in various files
sed -E -i "s/^version = .*$/version = \"${1#v}\"/" Cargo.toml pyproject.toml
sed -E -i "s/rev: v.*$/rev: v${1#v}/" README.md
sed -E -i "s/placeholder: \"[0-9]+\.[0-9]+\.[0-9]+\"$/placeholder: \"${1#v}\"/" .github/ISSUE_TEMPLATE/bug_report.yml
grep -rlZ NEXT_DJANGOFMT_VERSION crates/djangofmt_lint/src/rules | xargs -0 -r sed -i "s/NEXT_DJANGOFMT_VERSION/${1#v}/g"
# sync cargo.lock
cargo build
# update the changelog
# `uv run` puts the dev group's typos on PATH for the changelog's commit preprocessor.
uv run --only-dev git-cliff --tag "$1" -o
git add -u && pre-commit run || true
git add -u && pre-commit run

# generate a changelog for the tag message
export GIT_CLIFF_TEMPLATE="\
	{% for group, commits in commits | group_by(attribute=\"group\") %}
	{{ group | upper_first }}\
	{% for commit in commits %}
		- {% if commit.breaking %}(breaking) {% endif %}{{ commit.message | upper_first }} ({{ commit.id | truncate(length=7, end=\"\") }})\
	{% endfor %}
	{% endfor %}"
changelog=$(uv run --only-dev git-cliff --unreleased --strip all)

# prompt before this
echo -n "Ready to commit and tag release $1? [y/N] "
read -r response
if [[ ! "$response" =~ ^[yY]([eE][sS])?$ ]]; then
	echo "Release cancelled."
	exit 1
fi

git commit -m "chore(release): prepare for $1"
git tag -a "$1" -m "Release $1" -m "$changelog"
echo "Done!"
echo "Now push the commit (git push) and the tag (git push --tags),"
echo "then start the release: gh workflow run release.yml -f tag=$1"
