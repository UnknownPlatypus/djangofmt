ecosystem_cache_dir := quote(cache_directory() / "djangofmt-ecosystem-repos")
export INSTA_UPDATE := "always"

# `uv run` recipes pass `--only-dev`/`--only-group`: both omit the root project,
# so uv never maturin-compiles the djangofmt wheel just to run a dev tool.

# List all commands
_default:
    @just --list  --unsorted

# Bootstrap your environment
[group('dev')]
bootstrap:
    uv tool install pre-commit
    pre-commit install
    uv sync
    rustup component add llvm-tools-preview

# Run clippy on all targets and features
[group('dev')]
lint:
    cargo clippy --all-targets --all-features

# Run the full test suite, accepting snapshot updates automatically.
[group('dev')]
test:
    cargo test --workspace --all-features

# Pre-merge request checks
[group('dev')]
pre-mr-check:
    SKIP=actionlint,renovate-config-validator pre-commit run -a
    uv run --only-dev maturin develop
    just lint
    just test
    just docs-build

# Download markuplint's HTML spec and regenerate the lint attribute tables from it
[group('dev')]
html-spec version="5.6.1":
    mkdir -p target/html-spec
    curl -sSfL https://registry.npmjs.org/@markuplint/html-spec/-/html-spec-{{ version }}.tgz | tar -xz -C target/html-spec
    cargo run -p djangofmt_dev -- generate-html-spec
    cargo fmt

# Regenerate the per-rule documentation under docs/rules/ and docs/rules.md
# (and sync README/CONTRIBUTING into docs/).
[group('docs')]
docs-generate:
    cargo run -p djangofmt_dev -- generate-all

# Build the Zensical docs site into `site/` (regenerates docs first).
[group('docs')]
docs-build: docs-generate
    uv run --only-group docs zensical build --clean --strict --config-file .mkdocs.yml

# Serve the Zensical docs site with live-reload (regenerates docs first).
[group('docs')]
docs-dev: docs-generate
    uv run --only-group docs zensical serve --config-file .mkdocs.yml

# Build playground WASM package
[group('playground')]
playground-wasm-build:
    wasm-pack build --target web crates/djangofmt_wasm --out-dir ../../playground/pkg

# Run playground dev server (builds WASM first)
[group('playground')]
[working-directory('playground')]
playground-dev: playground-wasm-build
    deno install
    deno task dev

# Setup python benchmarks
[group('bench')]
setup-bench-py:
    cargo build --release -p djangofmt
    uv sync --project ./python/benchmarks -p 3.12
    npm ci --prefix ./python/benchmarks

# Run python benchmarks on a directory of templates
[group('bench')]
[working-directory('python/benchmarks')]
bench-py dir: setup-bench-py
    uv run ./run_formatter.sh {{ dir }}

# Render the benchmark chart from chart.vl.json (light + dark SVG)
[group('bench')]
[working-directory('python/benchmarks')]
bench-chart:
    #!/usr/bin/env bash
    set -euo pipefail

    # Both schemes share one spec and differ only by the `labelColor` config param.
    rendered=()
    for scheme in "light:#333333" "dark:#c9d1d9"; do
        svg="benchmark-${scheme%%:*}.svg"
        deno eval --quiet '
            const spec = JSON.parse(Deno.readTextFileSync("chart.vl.json"));
            spec.config.params.find((p) => p.name === "labelColor").value = Deno.args[0];
            console.log(JSON.stringify(spec));
        ' "${scheme#*:}" | deno run --allow-env npm:vega-lite@6.4.3/vl2svg >"$svg"
        rendered+=("$PWD/$svg")
    done

    echo "Generated light/dark benchmark svgs!"
    echo "${rendered[*]}"
    firefox-nightly ${rendered[*]}

# Generate HTML coverage report and open in browser
[group('dev')]
coverage:
    uv run --only-dev cargo llvm-cov --workspace --exclude djangofmt_dev --html --open

# Generate LCOV coverage report
[group('dev')]
coverage-lcov:
    uv run --only-dev cargo llvm-cov --workspace --exclude djangofmt_dev --lcov --output-path lcov.info

# Run mutation testing, e.g. `just mutants -j4 -f 'crates/djangofmt_syntax/**'`
[group('dev')]
mutants *args="":
    INSTA_UPDATE=no cargo mutants {{ args }}

# Report the largest functions and crates in the release binary
[group('dev')]
bloat:
    RUSTFLAGS="-C debuginfo=2 -C strip=none" uv run --only-dev cargo bloat --release -p djangofmt -n 15
    RUSTFLAGS="-C debuginfo=2 -C strip=none" uv run --only-dev cargo bloat --release -p djangofmt --crates -n 15

# Fuzz the formatter (requires: rustup toolchain install nightly)
[group('dev')]
fuzz time="0" *args="":
    @mkdir -p fuzz/corpus/fmt_idempotency
    @if ls fuzz/corpus/fmt_idempotency | grep -qE '^(crash|leak|oom|timeout|slow-unit|minimized-from)-'; then \
        echo "error: fuzz/corpus/fmt_idempotency holds libFuzzer artifacts (crash-*, oom-*, ...) that abort the corpus replay, move them to fuzz/artifacts/" >&2; \
        exit 1; \
    fi
    uv run --only-dev cargo +nightly fuzz run -s none fmt_idempotency \
        fuzz/corpus/fmt_idempotency \
        crates/djangofmt/tests/fmt \
        crates/djangofmt/tests/parse_error \
        crates/djangofmt_lint/tests/check \
        crates/djangofmt_corpus/resources \
        -- -dict=fuzz/django.dict -timeout=2 -max_total_time={{ time }} {{ args }}

# Minimize a fuzz crash artifact from fuzz/artifacts/fmt_idempotency/
[group('dev')]
fuzz-min artifact:
    uv run --only-dev cargo +nightly fuzz tmin -s none fmt_idempotency {{ artifact }}

# Run rust micro-benchmarks
[group('bench')]
bench-rs:
    cargo bench -p djangofmt_benchmark

# Benchmark dev vs system djangofmt on HTML files
[group('bench')]
benchmark-git-repo repo_path:
    #!/usr/bin/env bash
    set -euo pipefail

    REPO_DIR=$(realpath "{{ repo_path }}")
    ROOT_DIR=$(pwd)
    TEMP_DIR="/tmp/benchmark-djangofmt-$(date +%Y-%m-%dT%H:%M:%S%Z)"
    DJANGOFMT_DEV="$ROOT_DIR/target/release/djangofmt"
    FILES_LIST="$TEMP_DIR/files.txt"

    # 1. Build release version
    echo "Building release version of djangofmt..."
    cargo build -p djangofmt --release

    # 2. Create clean environment & selectively copy HTML
    echo "Creating lean benchmark environment at $TEMP_DIR..."
    mkdir -p "$TEMP_DIR"

    # Use rsync to mirror ONLY the directory structure and .html files
    rsync -am --include='*.html' --include='*/' --exclude='*' "$REPO_DIR/" "$TEMP_DIR/"

    cd "$TEMP_DIR"

    # 3. Initialize a fresh git repo for the benchmark reset logic
    # This allows 'git checkout .' to work between hyperfine runs
    git init -q
    git add .
    git -c user.email="benchmark@local" -c user.name="benchmark" commit -m "initial" -q

    # 4. Generate the file list for xargs
    find . -type f -name "*.html" -print0 > "$FILES_LIST"
    FILE_COUNT=$(tr -cd '\0' < "$FILES_LIST" | wc -c)

    if [ "$FILE_COUNT" -eq 0 ]; then
        echo "Error: No HTML files found in $REPO_DIR"
        exit 1
    fi

    echo "Found $FILE_COUNT HTML files to benchmark"

    # 5. Setup commands
    DEV_CMD="xargs -0 -a \"$FILES_LIST\" \"$DJANGOFMT_DEV\" --profile django --line-length 120"
    SYS_CMD="xargs -0 -a \"$FILES_LIST\" djangofmt --profile django --line-length 120"
    # Get versions
    DEV_VERSION=$("$DJANGOFMT_DEV" --version | cut -d" " -f2)
    SYS_VERSION=$(djangofmt --version 2>/dev/null | cut -d" " -f2 || echo "not found")

    echo "Benchmarking dev ($DEV_VERSION) vs system ($SYS_VERSION)"

    # 6. Run benchmark
    # We reset files to unformatted state before every single run
    hyperfine --ignore-failure \
        --warmup 1 \
        --prepare "git checkout . -q" \
        "$DEV_CMD" \
        "$SYS_CMD"

# Run formatter ecosystem checks
[group('ecosystem-check')]
ecosystem-check baseline comparison *args:
    cargo build -p djangofmt
    uv run --only-dev ecosystem-check format {{ baseline }} {{ comparison }} --cache-dir {{ ecosystem_cache_dir }} {{ args }}

# Run formatter ecosystem checks comparing debug build to system djangofmt
[group('ecosystem-check')]
ecosystem-check-dev:
    cargo build -p djangofmt
    uv run --only-dev ecosystem-check format djangofmt "target/debug/djangofmt" --cache-dir {{ ecosystem_cache_dir }}

# Run formatter ecosystem checks comparing djangofmt debug build to 'djade' or 'rustywind'
[arg('external-formatter', pattern='djade|rustywind')]
[group('ecosystem-check')]
ecosystem-check-stability external-formatter:
    cargo build -p djangofmt
    uv run --only-dev ecosystem-check format {{ external-formatter }} "target/debug/djangofmt" --cache-dir {{ ecosystem_cache_dir }} --format-comparison base-then-comp-converge

# Run linter ecosystem checks
[group('ecosystem-check')]
ecosystem-check-lint baseline comparison *args:
    cargo build -p djangofmt
    uv run --only-dev ecosystem-check check {{ baseline }} {{ comparison }} --cache-dir {{ ecosystem_cache_dir }} {{ args }}

# Run linter ecosystem checks comparing debug build to system djangofmt
[group('ecosystem-check')]
ecosystem-check-lint-dev:
    cargo build -p djangofmt
    uv run --only-dev ecosystem-check check djangofmt "target/debug/djangofmt" --cache-dir {{ ecosystem_cache_dir }}

# Check that formatting keeps ecosystem templates parseable by Django or Jinja
[group('ecosystem-check')]
ecosystem-check-validate executable="target/debug/djangofmt" *args:
    cargo build -p djangofmt
    uv run --only-dev ecosystem-check validate {{ executable }} --cache-dir {{ ecosystem_cache_dir }} {{ args }}

# Clean ecosystem check git repos cache
[group('ecosystem-check')]
ecosystem-check-clean-cache:
    rm -rf {{ ecosystem_cache_dir }}
