# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "rich",
# ]
# ///
"""
Benchmarking tool for Rust compilation profiles.

Builds binaries with various LTO and codegen-unit configurations.
Then measures binary sizes, build times, and performance using hyperfine.

It should be provided with a file containing a list of html file to format.

Usage:
    uv run --script python/benchmark_cargo_profiles.py --files-list /path/to/your/files-list

Instruction counts need `kernel.perf_event_paranoid` <= 2.
On hybrid Intel CPUs, pin to the performance cores (e.g. `taskset -c 0-11`),
since the counters only cover one core type.

06/03/2025 (strip=false):
┏━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━━━━━━━┓
┃ Profile      ┃ Build Time (s) ┃ Binary Size (MB) ┃ Wheel Size (MB) ┃ Benchmark Time Avg (ms) ┃ Benchmark Time ±σ (ms) ┃
┡━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━━━━━━━┩
│ ltofat_cg16  │          19.28 │             3.49 │            1.30 │                   19.28 │                   0.70 │
│ ltofat_cg1   │          18.95 │             3.29 │            1.24 │                   19.42 │                   0.74 │
│ ltothin_cg1  │          10.97 │             3.58 │            1.27 │                   19.43 │                   0.84 │
│ ltothin_cg16 │           8.49 │             4.25 │            1.37 │                   19.52 │                   0.64 │
│ ltono_cg1    │          10.12 │             3.55 │            1.25 │                   19.60 │                   0.85 │
│ ltono_cg16   │           8.41 │             4.25 │            1.36 │                   19.68 │                   0.70 │
└──────────────┴────────────────┴──────────────────┴─────────────────┴─────────────────────────┴────────────────────────┘
06/03/2025 (strip=true):
┏━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━━━━━━━┓
┃ Profile      ┃ Build Time (s) ┃ Binary Size (MB) ┃ Wheel Size (MB) ┃ Benchmark Time Avg (ms) ┃ Benchmark Time ±σ (ms) ┃
┡━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━━━━━━━┩
│ ltofat_cg1   │          19.27 │             2.89 │            1.24 │                   19.28 │                   0.69 │
│ ltothin_cg16 │           8.56 │             3.44 │            1.37 │                   19.29 │                   0.64 │
│ ltono_cg1    │          10.01 │             3.05 │            1.25 │                   19.35 │                   0.75 │
│ ltothin_cg1  │          10.97 │             3.05 │            1.27 │                   19.47 │                   0.68 │
│ ltofat_cg16  │          18.91 │             3.04 │            1.30 │                   19.48 │                   0.73 │
│ ltono_cg16   │           8.53 │             3.46 │            1.36 │                   19.62 │                   0.98 │
└──────────────┴────────────────┴──────────────────┴─────────────────┴─────────────────────────┴────────────────────────┘
20/12/2025 (strip=true) -- benchmark time are higher because my benchmark set of files increased:
┏━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━━━━━━━━┳━━━━━━━━━━━━━━━━━━━━━━━━┓
┃ Profile      ┃ Build Time (s) ┃ Binary Size (MB) ┃ Wheel Size (MB) ┃ Benchmark Time Avg (ms) ┃ Benchmark Time ±σ (ms) ┃
┡━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━━━━━━━━╇━━━━━━━━━━━━━━━━━━━━━━━━┩
│ ltofat_cg1   │          20.30 │             3.28 │            1.43 │                   29.11 │                   0.80 │
│ ltofat_cg16  │          19.77 │             3.46 │            1.50 │                   29.36 │                   0.87 │
│ ltothin_cg1  │          10.36 │             3.46 │            1.47 │                   30.21 │                   0.78 │
│ ltothin_cg16 │           7.83 │             3.91 │            1.59 │                   30.38 │                   0.82 │
│ ltono_cg1    │           9.48 │             3.46 │            1.44 │                   31.45 │                   0.88 │
│ ltono_cg16   │           6.95 │             3.96 │            1.58 │                   31.80 │                   0.65 │
└──────────────┴────────────────┴──────────────────┴─────────────────┴─────────────────────────┴────────────────────────┘
Based on https://github.com/astral-sh/ruff/pull/9031
"""

from __future__ import annotations

import argparse
import enum
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Sequence
from pathlib import Path
from subprocess import CompletedProcess
from typing import Any, Final, NamedTuple

from rich import print as _rich_print
from rich.console import Console
from rich.table import Table


class BuildResult(NamedTuple):
    binary_size_mb: float
    wheel_size_mb: float
    build_time_seconds: float


class BenchResult(NamedTuple):
    mean: float
    stddev: float
    instructions: float


class CodegenUnits(enum.IntEnum):
    ONE = 1
    SIXTEEN = 16


class LtoOptions(enum.Enum):
    FAT = "fat"
    THIN = "thin"
    NO = False


class Profile(NamedTuple):
    codegen_unit: CodegenUnits
    lto_option: LtoOptions

    def __str__(self) -> str:
        return f"lto{self.lto_option.name.lower()}_cg{self.codegen_unit}"


BENCHMARK_ARGS: Final[str] = "--profile django --line-length 120 --quiet"
WARMUP_RUNS: Final[int] = 10
BENCHMARK_RUNS: Final[int] = 100
CARGO_TOML_PATH: Final[Path] = Path("Cargo.toml")
ALL_PROFILES: Final[tuple[Profile, ...]] = tuple(
    Profile(codegen_unit, lto_option)
    for lto_option in LtoOptions
    for codegen_unit in CodegenUnits
)


def _run(cmd: Sequence[str], **kwargs: Any) -> CompletedProcess[str]:
    """Run subprocess and print stderr on failure"""
    try:
        return subprocess.run(cmd, check=True, **kwargs)
    except subprocess.CalledProcessError as e:
        if stderr := getattr(e, "stderr", None):
            print(f"Command failed: '{' '.join(cmd)}'", file=sys.stderr)
            print(stderr, file=sys.stderr)
        raise SystemExit(e.returncode) from None


def rich_print(msg: str) -> None:
    msg = f" {msg} ".center(80, "=")
    _rich_print(f"[bold cyan]{msg}[/bold cyan]")


def update_cargo_toml(initial_cargo_toml_content: str) -> None:
    """Create a temporary Cargo.toml based on the original"""
    rich_print("Setting up temporary Cargo.toml...")

    if "[profile.fatcg1]" in initial_cargo_toml_content:
        rich_print("Profiles already set-up in Cargo.toml")
    else:
        with open(CARGO_TOML_PATH, "a") as f:
            f.write(_generate_additional_profiles())
        rich_print("Profiles added to Cargo.toml")


def _generate_additional_profiles() -> str:
    """Generate Cargo.toml profiles for different configurations"""
    profile_strings = [
        "# Auto-generated profiles for benchmarking.\n",
        "# These will be removed after benchmarking completes.\n",
    ]
    for profile in ALL_PROFILES:
        profile_str = (
            f"[profile.{profile!s}]\n"
            f'inherits = "release"\n'
            f"lto = {repr(profile.lto_option.value).lower()}\n"
            f"codegen-units = {profile.codegen_unit}\n"
        )
        profile_strings.append(profile_str)

    return "\n".join(profile_strings)


def _get_file_size_mb(file_path: str) -> float:
    """Get file size in MB"""
    return os.path.getsize(file_path) / (1024 * 1024)


_PARSE_BUILD_TIME_SECONDS_PATTERN: Final[re.Pattern[str]] = re.compile(
    r"Finished .+ in (\d+\.\d+)s"
)


def _parse_build_time_seconds(output: str) -> float:
    """Parse build time from cargo output"""
    if match := _PARSE_BUILD_TIME_SECONDS_PATTERN.search(output):
        return float(match.group(1))
    return 0.0


def _sanity_checks(args: argparse.Namespace) -> None:
    """Check for required tool and files"""
    for tool in ["cargo", "maturin", "hyperfine"]:
        if not shutil.which(tool):
            rich_print(
                f"Error: {tool} not found. Please install it before running this script."
            )
            raise SystemExit(1)

    # Fail before the long builds if hardware counters are off (perf_event_paranoid > 2)
    _run(
        ["hyperfine", "--runs", "1", "--metrics", "instructions", "true"],
        capture_output=True,
        text=True,
    )

    if not CARGO_TOML_PATH.exists():
        raise FileNotFoundError(
            "Cargo.toml not found. Please run this script from your project root."
        )

    if not Path(args.files_list).exists():
        raise FileNotFoundError(
            f"{args.files_list} not found. Please provide a valid --files-list path."
        )


def build_binaries() -> dict[Profile, BuildResult]:
    """Build all binaries and wheels, measuring build time"""
    rich_print("Building binaries and wheels for each profile")

    # Clean target directory
    _run(["cargo", "clean"])

    # Create target/release directory
    os.makedirs("target/release", exist_ok=True)

    results = {}

    for profile in ALL_PROFILES:
        rich_print(f":wrench: Building profile: {profile}")

        # Build binary and get file size
        process = _run(
            ["cargo", "build", "--profile", str(profile)],
            capture_output=True,
            text=True,
        )
        binary_src = f"target/{profile}/djangofmt"
        binary_dest = f"target/release/djangofmt-{profile}"
        _run(["cp", binary_src, binary_dest])
        # shutil.copyfile(binary_src, binary_dest)
        # os.chmod(binary_dest, 0o777)

        # Parse build time
        build_time_seconds = _parse_build_time_seconds(process.stderr)
        if build_time_seconds is None:
            rich_print(f"Warning: Could not parse build time for profile {profile}")
            build_time_seconds = 0

        # Build wheel
        _run(
            [
                "maturin",
                "build",
                "--profile",
                str(profile),
            ],
        )
        # Find the wheel file
        if wheel_files := list(Path("target/wheels").glob("djangofmt*.whl")):
            latest_wheel = wheel_files[0]
            wheel_dest = f"target/release/djangofmt-{profile}.whl"
            shutil.copyfile(str(latest_wheel), wheel_dest)
            wheel_size_mb = _get_file_size_mb(wheel_dest)
        else:
            rich_print(f"Warning: No wheel found for profile {profile}")
            wheel_size_mb = 0

        # Store results
        results[profile] = BuildResult(
            binary_size_mb=_get_file_size_mb(binary_dest),
            wheel_size_mb=wheel_size_mb,
            build_time_seconds=build_time_seconds,
        )

    return results


def run_benchmarks(files_list_path: str) -> dict[Profile, BenchResult]:
    """Run benchmarks for all profiles and collect results"""
    rich_print("Running benchmarks")
    if not os.path.exists(files_list_path):
        raise FileNotFoundError(f"Files list not found at: {files_list_path}")

    with tempfile.NamedTemporaryFile() as f:
        benchmark_cmd = [
            "hyperfine",
            "-i",
            "--warmup",
            str(WARMUP_RUNS),
            "--runs",
            str(BENCHMARK_RUNS),
            "--export-json",
            f.name,
            "--metrics",
            "time_wall_clock,instructions",
            "--show-output",
        ]
        for profile in ALL_PROFILES:
            cmd_str = f'"xargs --max-procs=0 -a {files_list_path} ./target/release/djangofmt-{profile} {BENCHMARK_ARGS}"'
            benchmark_cmd.append(cmd_str)

        _run(" ".join(benchmark_cmd), shell=True)

        summaries = [result["summary"] for result in json.loads(f.read())["results"]]

        return {
            profile: BenchResult(
                summary["time_wall_clock"]["mean"],
                summary["time_wall_clock"]["stddev"],
                summary["instructions"]["mean"],
            )
            for profile, summary in zip(ALL_PROFILES, summaries, strict=True)
        }


def output_rich_table(
    build_results: dict[Profile, BuildResult], bench_results: dict[Profile, BenchResult]
) -> None:
    """Generate a formatted rich table with all results"""
    table = Table()

    # Add headers
    table.add_column("Profile", style="cyan")
    table.add_column("Build Time (s)", justify="right")
    table.add_column("Binary Size (MB)", justify="right")
    table.add_column("Wheel Size (MB)", justify="right")
    table.add_column("Benchmark Time Avg (ms)", justify="right")
    table.add_column("Benchmark Time ±σ (ms)", justify="right")
    table.add_column("Instructions (M)", justify="right")

    # Add content
    table_data = []
    for profile in ALL_PROFILES:
        build_info = build_results[profile]
        table_data.append(
            [
                str(profile),
                f"{build_info.build_time_seconds:.2f}",
                f"{build_info.binary_size_mb:.2f}",
                f"{build_info.wheel_size_mb:.2f}",
                f"{bench_results[profile].mean * 1000:.2f}",
                f"{bench_results[profile].stddev * 1000:.2f}",
                f"{bench_results[profile].instructions / 1e6:.1f}",
            ]
        )

    # Sort by instruction count, far less noisy than wall time
    for row in sorted(table_data, key=lambda x: float(x[6])):
        table.add_row(*row)

    Console().print(table)


def parse_arguments() -> argparse.Namespace:
    """Parse command line arguments"""
    parser = argparse.ArgumentParser(
        description="Build and benchmark different cargo profiles"
    )
    parser.add_argument(
        "--files-list",
        default="/tmp/files-list",
        help="Path to a file containing a list of html files path to format for benchmarking",
    )
    return parser.parse_args()


def main() -> int:
    args = parse_arguments()

    _sanity_checks(args)

    initial_cargo_toml_content = CARGO_TOML_PATH.read_text()
    try:
        update_cargo_toml(initial_cargo_toml_content)

        output_rich_table(build_binaries(), run_benchmarks(args.files_list))

    finally:
        # Reset the cargo toml file to the initial state
        CARGO_TOML_PATH.write_text(initial_cargo_toml_content)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
