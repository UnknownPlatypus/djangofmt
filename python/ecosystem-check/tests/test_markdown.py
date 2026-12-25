from __future__ import annotations

import unittest
from pathlib import Path
from typing import Final

from ecosystem_check.projects import ClonedRepository, GitDomain
from ecosystem_check.types import Diff, ParseRegressions

REPO: Final[ClonedRepository] = ClonedRepository(
    owner="o",
    name="n",
    ref=None,
    domain=GitDomain.GITHUB,
    commit_hash="c",
    path=Path(),
)
FILE: Final[str] = "templates/a'`.html"
LINK: Final[str] = "<a href='https://github.com/o/n/blob/c/templates/a%27%60.html"


class HostileTemplateTest(unittest.TestCase):
    def test_backticks_do_not_close_the_diff_block(self) -> None:
        lines = [f"--- a/{FILE}", f"+++ b/{FILE}", "@@ -1,2 +1,2 @@"]
        hunk = [" ````", "-<p >", "+<p>"]

        self.assertEqual(
            Diff([*lines, *hunk]).format_markdown(REPO).splitlines(),
            [f"{LINK}#L1-L3'>``` {FILE}~L1 ```</a>", "`````diff", *hunk, "`````"],
        )

    def test_parse_error_stays_in_its_code_span(self) -> None:
        self.assertEqual(
            ParseRegressions({FILE: "bad ``` tag\n\n@user"}).format_markdown(REPO),
            f"- {LINK}'>``` {FILE} ```</a>: ```` bad ``` tag @user ````",
        )
