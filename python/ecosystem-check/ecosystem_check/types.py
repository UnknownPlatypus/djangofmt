from __future__ import annotations

import dataclasses
import difflib
from collections.abc import Iterable, Iterator
from dataclasses import dataclass, is_dataclass
from functools import cached_property
from typing import TYPE_CHECKING, Any, override

from unidiff import PatchSet

from ecosystem_check.markdown import code_block, code_span, format_patchset

if TYPE_CHECKING:
    from ecosystem_check.projects import ClonedRepository, Project


class Serializable:
    """
    Allows serialization of content by casting to a JSON-compatible type.
    """

    def jsonable(self) -> Any:
        # Default implementation for dataclasses
        if is_dataclass(self) and not isinstance(self, type):
            return dataclasses.asdict(self)

        raise NotImplementedError()


class Diff(Serializable):
    """A full diff for a project"""

    def __init__(self, lines: Iterable[str], leading_spaces: int = 0) -> None:
        self.lines = list(lines)

        # Compute added and removed lines once
        self.added = [
            line[2:]
            for line in self.lines
            if line.startswith(f"+{' ' * leading_spaces}")
            # Do not include patch headers
            and not line.startswith("+++")
        ]
        self.removed = [
            line[2:]
            for line in self.lines
            if line.startswith(f"-{' ' * leading_spaces}")
            # Do not include patch headers
            and not line.startswith("---")
        ]

    def __bool__(self) -> bool:
        return bool(self.added or self.removed)

    def __iter__(self) -> Iterator[str]:
        yield from self.lines

    @cached_property
    def patch_set(self) -> PatchSet:
        return PatchSet("\n".join(self.lines))

    @property
    def modified_files(self) -> int:
        return len(self.patch_set.modified_files)

    @property
    def lines_added(self) -> int:
        return len(self.added)

    @property
    def lines_removed(self) -> int:
        return len(self.removed)

    @override
    def jsonable(self) -> Any:
        return self.lines

    def format_markdown(self, repo: ClonedRepository) -> str:
        return format_patchset(self.patch_set, repo)


class HistoriesForHunks(list[Diff]):
    """A collection of git histories for Hunks"""

    def __bool__(self) -> bool:
        return any(diff for diff in self)

    @property
    def modified_files(self) -> int:
        file_paths = set()
        for diff in self:
            for patch_file in diff.patch_set.modified_files:
                file_paths.add(patch_file.path)

        return len(file_paths)

    @property
    def lines_added(self) -> int:
        return sum(diff.patch_set.added for diff in self)

    @property
    def lines_removed(self) -> int:
        return sum(diff.patch_set.removed for diff in self)

    def format_markdown(self, repo: ClonedRepository) -> str:
        return "\n---\n".join(
            format_patchset(
                patch_set=diff.patch_set,
                repo=repo,
                commit_msgs=[
                    line.strip() for line in diff.lines if "Formatted with " in line
                ],
            )
            for diff in self
        )


class CheckDiff(Serializable):
    """Difference in check (lint) behavior between baseline and comparison."""

    def __init__(
        self, baseline_output: str, comparison_output: str, fix_diff: Diff
    ) -> None:
        self.fix_diff = fix_diff

        # Sort lines before diffing, diagnostic output order is not guaranteed
        self._diff_lines = list(
            difflib.unified_diff(
                sorted(baseline_output.splitlines(keepends=True)),
                sorted(comparison_output.splitlines(keepends=True)),
                fromfile="baseline",
                tofile="comparison",
            )
        )

    def __bool__(self) -> bool:
        return bool(self._diff_lines or self.fix_diff)

    @property
    def diagnostics_added(self) -> int:
        return sum(
            1
            for line in self._diff_lines
            if line.startswith("+") and not line.startswith("+++")
        )

    @property
    def diagnostics_removed(self) -> int:
        return sum(
            1
            for line in self._diff_lines
            if line.startswith("-") and not line.startswith("---")
        )

    @override
    def jsonable(self) -> Any:
        return {
            "diagnostics": self._diff_lines,
            "fixes": self.fix_diff.jsonable(),
        }

    def format_markdown(self, repo: ClonedRepository) -> str:
        lines: list[str] = []
        if self.fix_diff:
            lines.append(self.fix_diff.format_markdown(repo=repo))
        if self._diff_lines:
            lines.append("**Diagnostics:**")
            diagnostics = "\n".join(line.rstrip("\n") for line in self._diff_lines)
            lines.append(code_block(diagnostics, "diff"))
        return "\n".join(lines)


@dataclass(frozen=True, slots=True, kw_only=True)
class HunkDetail:
    """The minimal details of a patch hunk that makes it unique."""

    path: str
    start: int
    length: int


class ParseRegressions(dict[str, str]):
    """Templates that parsed before formatting but not after, mapped to the new parse error."""

    def format_markdown(self, repo: ClonedRepository) -> str:
        return "\n".join(
            f"- <a href='{repo.url_for(path)}'>{code_span(path)}</a>: {code_span(error)}"
            for path, error in self.items()
        )


@dataclass(frozen=True, slots=True, kw_only=True)
class Result(Serializable):
    """
    The result of an ecosystem check for a collection of projects.
    """

    errored: list[tuple[Project, BaseException]]
    completed: list[tuple[Project, Comparison]]


@dataclass(frozen=True, slots=True, kw_only=True)
class Comparison(Serializable):
    """
    The result of a completed ecosystem comparison for a single project.
    """

    diff: Diff | HistoriesForHunks | CheckDiff | ParseRegressions
    repo: ClonedRepository


class ToolError(Exception):
    """An error reported by the checked executable."""
