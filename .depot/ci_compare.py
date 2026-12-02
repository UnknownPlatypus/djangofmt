#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Compare CI job timings between GitHub Actions and Depot CI.

Collects job-level timings from both systems into a local JSONL store, then
reports per-job medians/p90s, paired deltas on commits both systems built,
time-to-all-green per run, and pass/fail disagreements.

    uv run .depot/ci_compare.py collect --repo UnknownPlatypus/djangofmt --since 2026-12-07
    uv run .depot/ci_compare.py report --since 2026-12-14 > ci-report.md

Run `collect` at least weekly: `depot ci workflow list` only returns the 200
most recent workflows. Runs already in the store are skipped, so re-running
`collect` is cheap.

Needs `gh` (authenticated) and `depot` (logged in, or DEPOT_TOKEN set).
"""

from __future__ import annotations

import argparse
import csv
import json
import subprocess
import sys
from collections import defaultdict
from datetime import datetime
from pathlib import Path
from types import MappingProxyType
from typing import Any, Final

Record = dict[str, Any]

DEFAULT_STORE: Final[Path] = Path("ci-data/jobs.jsonl")
GH_WORKFLOW_FILE: Final[str] = "ci.yml"
DEPOT_WORKFLOW_PATH: Final[str] = ".depot/workflows/ci.yml"
DEPOT_TERMINAL: Final[frozenset[str]] = frozenset({"finished", "failed", "cancelled"})
DEPOT_TO_CONCLUSION: Final[MappingProxyType[str, str]] = MappingProxyType(
    {
        "finished": "success",
        "failed": "failure",
    }
)
SYSTEMS: Final[tuple[str, ...]] = ("github", "depot")


def run(cmd: list[str]) -> str:
    try:
        return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
    except FileNotFoundError:
        sys.exit(f"error: `{cmd[0]}` is not installed or not on PATH")
    except subprocess.CalledProcessError as exc:
        sys.exit(f"error: {' '.join(cmd)}\n{exc.stderr.strip()}")


def run_json(cmd: list[str]) -> Any:
    return json.loads(run(cmd) or "null")


def run_json_lines(cmd: list[str]) -> list[Record]:
    return [json.loads(line) for line in run(cmd).splitlines() if line.strip()]


def parse_ts(value: str | None) -> datetime | None:
    return datetime.fromisoformat(value.replace("Z", "+00:00")) if value else None


def seconds(start: str | None, end: str | None) -> float | None:
    a, b = parse_ts(start), parse_ts(end)
    return (b - a).total_seconds() if a and b else None


def pick(obj: Record, *keys: str) -> Any:
    """Depot's job JSON isn't fully documented, so probe a few likely key names."""
    for key in keys:
        if obj.get(key):
            return obj[key]
    return None


def load_store(path: Path) -> list[Record]:
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


def append_store(path: Path, records: list[Record]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a") as fh:
        fh.writelines(f"{json.dumps(rec)}\n" for rec in records)


def collect_github(repo: str, since: str | None, known: set[str]) -> list[Record]:
    cmd = [
        "gh",
        "api",
        "-X",
        "GET",
        "--paginate",
        f"repos/{repo}/actions/workflows/{GH_WORKFLOW_FILE}/runs",
        "-f",
        "per_page=100",
        "-f",
        "status=completed",
        "--jq",
        ".workflow_runs[] | {id, head_sha, event, created_at, head_repo: .head_repository.full_name}",
    ]
    if since:
        cmd += ["-f", f"created=>={since}"]

    records = []
    for wf_run in run_json_lines(cmd):
        run_id = str(wf_run["id"])
        if run_id in known:
            continue
        jobs = run_json_lines(
            [
                "gh",
                "api",
                "-X",
                "GET",
                "--paginate",
                f"repos/{repo}/actions/runs/{run_id}/jobs",
                "-f",
                "per_page=100",
                "-f",
                "filter=all",
                "--jq",
                ".jobs[] | {name, conclusion, run_attempt, created_at, started_at, completed_at}",
            ]
        )
        records += [
            {
                "system": "github",
                "run_id": run_id,
                "head_sha": wf_run["head_sha"],
                "event": wf_run["event"],
                "same_repo": wf_run.get("head_repo") == repo,
                "run_created_at": wf_run["created_at"],
                "job": job["name"],
                "attempt": job.get("run_attempt") or 1,
                "conclusion": job.get("conclusion"),
                "queue_s": seconds(job.get("created_at"), job.get("started_at")),
                "duration_s": seconds(job.get("started_at"), job.get("completed_at")),
                "finished_at": job.get("completed_at"),
            }
            for job in jobs
        ]
        print(f"github: run {run_id} -> {len(jobs)} jobs", file=sys.stderr)
    return records


def depot_wanted(wf: Record, since: str | None, known: set[str]) -> bool:
    return (
        wf.get("workflow_path") == DEPOT_WORKFLOW_PATH
        and wf["workflow_id"] not in known
        and wf.get("status") in DEPOT_TERMINAL
        and not (since and wf.get("created_at", "") < since)
    )


def depot_records(wf: Record, detail: Record) -> list[Record]:
    run_info = detail.get("run", {})
    records = []
    for job in detail.get("jobs", []):
        for att in job.get("attempts") or [job]:
            status = att.get("status") or job.get("status")
            started = pick(att, "started_at", "startedAt", "started")
            finished = pick(
                att, "finished_at", "finishedAt", "completed_at", "finished"
            )
            created = pick(att, "created_at", "createdAt", "queued_at") or pick(
                job, "created_at"
            )
            records.append(
                {
                    "system": "depot",
                    "run_id": wf["workflow_id"],
                    "head_sha": run_info.get("head_sha") or wf.get("head_sha"),
                    "event": run_info.get("trigger") or wf.get("trigger"),
                    "same_repo": True,  # Depot CI doesn't run fork PRs yet
                    "run_created_at": run_info.get("created_at")
                    or wf.get("created_at"),
                    "job": job.get("job_display_name") or job.get("job_key"),
                    "attempt": att.get("attempt") or 1,
                    "conclusion": DEPOT_TO_CONCLUSION.get(status, status),
                    "queue_s": seconds(created, started),
                    "duration_s": seconds(started, finished),
                    "finished_at": finished,
                }
            )
    return records


def collect_depot(
    repo: str, since: str | None, known: set[str], org: str | None, debug: bool
) -> list[Record]:
    org_args = ["--org", org] if org else []
    listing = run_json(
        [
            "depot",
            "ci",
            "workflow",
            "list",
            "--repo",
            repo,
            "-n",
            "200",
            "-o",
            "json",
            *org_args,
        ]
    )
    if isinstance(listing, dict):
        listing = listing.get("workflows", [])

    records: list[Record] = []
    for wf in listing or []:
        if not depot_wanted(wf, since, known):
            continue
        detail = run_json(
            [
                "depot",
                "ci",
                "workflow",
                "show",
                wf["workflow_id"],
                "-o",
                "json",
                *org_args,
            ]
        )
        if debug:
            print(json.dumps(detail, indent=2), file=sys.stderr)
            debug = False  # one sample is enough
        records += depot_records(wf, detail)
        print(
            f"depot: workflow {wf['workflow_id']} -> {len(detail.get('jobs', []))} jobs",
            file=sys.stderr,
        )

    missing_ts = sum(
        r["conclusion"] == "success" and r["duration_s"] is None for r in records
    )
    if missing_ts:
        print(
            f"warning: {missing_ts} finished Depot attempts had no timestamps. Run "
            "`collect --debug` to see the raw JSON and adjust the keys in depot_records().",
            file=sys.stderr,
        )
    return records


def cmd_collect(args: argparse.Namespace) -> None:
    known = {r["run_id"] for r in load_store(args.store)}
    new = []
    if not args.skip_github:
        new += collect_github(args.repo, args.since, known)
    if not args.skip_depot:
        new += collect_depot(args.repo, args.since, known, args.org, args.debug)
    append_store(args.store, new)
    print(f"stored {len(new)} job records in {args.store}", file=sys.stderr)


def pct(values: list[float], q: float) -> float | None:
    if not values:
        return None
    s = sorted(values)
    k = (len(s) - 1) * q
    lo, hi = int(k), min(int(k) + 1, len(s) - 1)
    return s[lo] + (s[hi] - s[lo]) * (k - lo)


def fmt(sec: float | None, signed: bool = False) -> str:
    if sec is None:
        return "-"
    sign = (
        ("+" if sec > 0 else "-" if sec < 0 else "")
        if signed
        else ("-" if sec < 0 else "")
    )
    whole = abs(round(sec))
    return f"{sign}{whole // 60}:{whole % 60:02d}"


def table(headers: list[str], rows: list[list[Any]]) -> str:
    lines = [f"| {' | '.join(headers)} |", f"|{'---|' * len(headers)}"]
    lines += [f"| {' | '.join(str(c) for c in row)} |" for row in rows]
    return "\n".join(lines)


def pair_key(r: Record) -> tuple[str, str, str]:
    return r["head_sha"], r["event"], r["job"]


def whole_workflow(recs: list[Record], first: list[Record]) -> list[str]:
    """Time to all green: run created -> last job finished, for fully green runs."""
    by_run: defaultdict[tuple[str, str], list[Record]] = defaultdict(list)
    for r in first:
        by_run[r["system"], r["run_id"]].append(r)
    wall: defaultdict[str, list[float]] = defaultdict(list)
    for (system, _), jobs in by_run.items():
        ran = [j for j in jobs if j["conclusion"] != "skipped"]
        if ran and all(j["conclusion"] == "success" and j["finished_at"] for j in ran):
            elapsed = seconds(
                jobs[0]["run_created_at"], max(j["finished_at"] for j in ran)
            )
            if elapsed is not None:
                wall[system].append(elapsed)
    rows = []
    for s in SYSTEMS:
        runs = [k for k in by_run if k[0] == s]
        failed = sum(any(j["conclusion"] == "failure" for j in by_run[k]) for k in runs)
        reruns = len(
            {r["run_id"] for r in recs if r["system"] == s and r["attempt"] > 1}
        )
        failed_share = f"{failed / len(runs):.0%}" if runs else "-"
        rows.append(
            [
                s,
                len(runs),
                fmt(pct(wall[s], 0.5)),
                fmt(pct(wall[s], 0.9)),
                failed_share,
                reruns,
            ]
        )
    headers = [
        "system",
        "runs",
        "all-green p50",
        "all-green p90",
        "runs with a failure",
        "re-run",
    ]
    return ["## Whole workflow\n", table(headers, rows), ""]


def per_job(ok: list[Record]) -> list[str]:
    per: defaultdict[str, defaultdict[str, list[float]]] = defaultdict(
        lambda: defaultdict(list)
    )
    queue: defaultdict[str, defaultdict[str, list[float]]] = defaultdict(
        lambda: defaultdict(list)
    )
    for r in ok:
        per[r["job"]][r["system"]].append(r["duration_s"])
        if r["queue_s"] is not None:
            queue[r["job"]][r["system"]].append(r["queue_s"])
    rows = []
    for job in sorted(per):
        g, d = per[job]["github"], per[job]["depot"]
        g50, d50 = pct(g, 0.5), pct(d, 0.5)
        delta = None if g50 is None or d50 is None else d50 - g50
        rows.append(
            [
                job,
                len(g),
                fmt(g50),
                fmt(pct(g, 0.9)),
                len(d),
                fmt(d50),
                fmt(pct(d, 0.9)),
                fmt(delta, signed=True),
                fmt(pct(queue[job]["github"], 0.5)),
                fmt(pct(queue[job]["depot"], 0.5)),
            ]
        )
    headers = [
        "job",
        "GH n",
        "GH p50",
        "GH p90",
        "Depot n",
        "Depot p50",
        "Depot p90",
        "Δ p50",
        "GH queue p50",
        "Depot queue p50",
    ]
    return ["## Per job (all runs)\n", table(headers, rows), ""]


def paired(ok: list[Record]) -> list[str]:
    """Same commit + event + job built by both systems."""
    gh_ok = {pair_key(r): r for r in ok if r["system"] == "github"}
    pairs: defaultdict[str, list[float]] = defaultdict(list)
    for r in ok:
        if r["system"] == "depot" and pair_key(r) in gh_ok:
            pairs[r["job"]].append(r["duration_s"] - gh_ok[pair_key(r)]["duration_s"])
    rows = [
        [
            job,
            len(deltas),
            fmt(pct(deltas, 0.5), signed=True),
            f"{sum(x < 0 for x in deltas) / len(deltas):.0%}",
        ]
        for job, deltas in sorted(pairs.items())
    ]
    body = (
        table(["job", "pairs", "median Δ", "Depot faster"], rows)
        if rows
        else "_No pairs yet._"
    )
    return [
        "## Paired (same commit on both)\n",
        "Negative Δ means Depot was faster.\n",
        body,
        "",
    ]


def disagreements(first: list[Record]) -> list[str]:
    """One system passed, the other failed, same commit + job."""
    verdict: defaultdict[tuple[str, str, str], dict[str, str]] = defaultdict(dict)
    for r in first:
        if r["conclusion"] in {"success", "failure"}:
            verdict[pair_key(r)][r["system"]] = r["conclusion"]
    rows = [
        [sha[:10], event, job, v["github"], v["depot"]]
        for (sha, event, job), v in sorted(verdict.items())
        if len(v) == 2 and v["github"] != v["depot"]
    ]
    body = (
        table(["sha", "event", "job", "GitHub", "Depot"], rows)
        if rows
        else "_None: both systems agreed on every paired job._"
    )
    return ["## Disagreements\n", body, ""]


def cmd_report(args: argparse.Namespace) -> None:
    recs = [
        r
        for r in load_store(args.store)
        if r.get("same_repo") and (not args.since or r["run_created_at"] >= args.since)
    ]
    if not recs:
        sys.exit("no records: run `collect` first (or check --since)")
    if args.csv:
        with Path(args.csv).open("w", newline="") as fh:
            writer = csv.DictWriter(fh, fieldnames=sorted({k for r in recs for k in r}))
            writer.writeheader()
            writer.writerows(recs)

    first = [r for r in recs if r["attempt"] == 1]
    ok = [
        r for r in first if r["conclusion"] == "success" and r["duration_s"] is not None
    ]
    since = f", since {args.since}" if args.since else ""
    out = [
        "# CI comparison: GitHub Actions vs Depot CI\n",
        f"Same-repo runs only{since}. Durations are m:ss, first attempts, successful jobs.\n",
        *whole_workflow(recs, first),
        *per_job(ok),
        *paired(ok),
        *disagreements(first),
    ]
    print("\n".join(out))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--store", type=Path, default=DEFAULT_STORE, help="JSONL data file"
    )
    sub = parser.add_subparsers(dest="command", required=True)

    c = sub.add_parser(
        "collect", help="fetch new runs from gh and depot into the store"
    )
    c.add_argument("--repo", required=True, help="owner/repo")
    c.add_argument("--since", help="ISO date, e.g. 2026-12-07")
    c.add_argument("--org", help="Depot organization ID (if you belong to several)")
    c.add_argument("--skip-github", action="store_true")
    c.add_argument("--skip-depot", action="store_true")
    c.add_argument(
        "--debug", action="store_true", help="print one raw Depot workflow JSON"
    )
    c.set_defaults(func=cmd_collect)

    r = sub.add_parser("report", help="print a markdown comparison report")
    r.add_argument(
        "--since", help="ignore runs created before this ISO date (e.g. cache warm-up)"
    )
    r.add_argument("--csv", help="also write all records to this CSV file")
    r.set_defaults(func=cmd_report)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
