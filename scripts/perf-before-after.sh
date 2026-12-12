#!/usr/bin/env bash
# Before/after measurements for a request-path change (Epic 17 testing standard, gates 1 to 6).
#
#   scripts/perf-before-after.sh <base-ref>
#
# Builds <base-ref> and the working tree (committed or not) side by side, measures both and prints
# the tables a PR body needs, as Markdown, for the three telemetry configurations (off, OTLP,
# JSON log):
#
#   1-2  allocations and bytes per request, every non-BFF scenario   benches/request_path.rs
#        (n = 1,000 x 5: short, so that no log rate limit changes a count)
#   3    allocations by stage (get_pet, BRRTR_BENCH_SITES=1, n=300)   same, --by-stage
#   4    latency: µs per request, interleaved, n = 5,000 x 5, two rounds; p50/p99 from run 5
#   5    throughput: the Goose load test against the release pet store: requests/s, failures
#   6    memory under load: peak and steady RSS of the pet store during run 5
#
# How the two builds are kept comparable:
#
# - Each ref is exported (no worktree, no clone) to <work>/<base|head>/src and built into its own
#   target directory there, so both binaries have the same layout and neither build touches the
#   checkout, its Cargo.lock or its target directory. The exports sit outside the checkout's
#   parent directories, so an ancestor `.cargo/config.toml` with `[patch]` entries does not
#   apply: both refs build with the dependencies their Cargo.lock pins, as CI does.
# - The instruments are the working tree's for both refs: benches/request_path.rs with
#   benches/support/, and the load generator (examples/api_load_test.rs). Only the library, the
#   templates and the pet store differ. If the base does not build with the working tree's bench
#   (an API the bench uses changed), the base keeps its own bench and the output says so.
# - Bench and pet store are the profiles the repo defines (bench inherits release: LTO, one
#   codegen unit, symbols kept). Sampled backtraces therefore name functions, not inlined
#   frames: what a release build inlined into `AppService::serve` is reported as
#   "service (unattributed)".
#
# Environment:
#   PERF_WORK       work directory (default: ${TMPDIR:-/tmp}/brrtr-perf-<checkout hash>); kept
#                   between runs so the second run of a ref is an incremental build
#   PERF_LAT_N      requests per latency round (default 5000; five rounds per run are built in)
#   PERF_ROUNDS     interleaved latency rounds per ref and configuration (default 2)
#   PERF_USERS      Goose users (default 500: enough that Goose's whole-millisecond percentiles
#                   are not all zero)
#   PERF_RUN_TIME   Goose run time (default 30s)
#   PERF_LOAD_ROUNDS  interleaved load rounds per ref and configuration (default 1)
#   PERF_PORT       first of two ports the pet stores listen on (default 18081)
#   PERF_CONFIGS    subset of "off otlp json_log" (default: all three)
#   PERF_STAGE_CONFIGS  configurations the by-stage table is sampled under (default "off";
#                   "off otlp json_log" for a change to telemetry)
#   PERF_SKIP_LOAD=1  gates 1 to 4 only
#   PERF_SKIP_BUILD=1 reuse the binaries of the last run (same refs)
#
# Output: Markdown on stdout, progress on stderr, raw files under <work>/out/.
# Needs: git, cargo, python3, tar, curl, ps. Run it on a quiet machine: it reports other cargo and
# rustc processes it sees, and the load figures of a busy machine are not worth much.

set -euo pipefail

usage() {
    awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"
    exit "${1:-0}"
}

[ $# -ge 1 ] || usage 2
case "$1" in -h | --help) usage 0 ;; esac
BASE_REF="$1"

ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"
BASE_SHA="$(git rev-parse --verify "${BASE_REF}^{commit}")"
HEAD_SHA="$(git rev-parse --verify HEAD)"
# What the head export holds beyond the commit: it copies modified and untracked (not ignored)
# files, so the report names both.
DIRTY=""
[ -z "$(git status --porcelain --untracked-files=no)" ] || DIRTY=" + uncommitted changes"
[ -z "$(git ls-files --others --exclude-standard | head -1)" ] || DIRTY="$DIRTY + untracked files"

hash_of() { printf '%s' "$1" | cksum | cut -d' ' -f1; }
WORK="${PERF_WORK:-${TMPDIR:-/tmp}/brrtr-perf-$(hash_of "$ROOT")}"
LAT_N="${PERF_LAT_N:-5000}"
ROUNDS="${PERF_ROUNDS:-2}"
USERS="${PERF_USERS:-500}"
RUN_TIME="${PERF_RUN_TIME:-30s}"
LOAD_ROUNDS="${PERF_LOAD_ROUNDS:-1}"
PORT="${PERF_PORT:-18081}"
CONFIGS="${PERF_CONFIGS:-off otlp json_log}"
STAGE_CONFIGS="${PERF_STAGE_CONFIGS:-off}"
OUT="$WORK/out"

log() { printf '[perf] %s\n' "$*" >&2; }

mkdir -p "$WORK/base" "$WORK/head"
rm -rf "$OUT"
mkdir -p "$OUT"

# ----------------------------------------------------------------------------------------------
# Export both refs
# ----------------------------------------------------------------------------------------------
export_base() {
    rm -rf "$WORK/base/src"
    mkdir -p "$WORK/base/src"
    # git archive stamps every file with the commit time, so re-exporting the same commit does
    # not invalidate the build.
    git archive "$BASE_SHA" | tar -x -C "$WORK/base/src"
}

export_head() {
    rm -rf "$WORK/head/src"
    mkdir -p "$WORK/head/src"
    # Tracked and untracked-but-not-ignored files that exist, with their mtimes.
    git ls-files -co --exclude-standard -z |
        while IFS= read -r -d '' f; do
            # `if`, not `&&`: a deleted file at the end of the list must not fail the pipeline.
            if [ -e "$f" ]; then
                printf '%s\0' "$f"
            fi
        done |
        tar --null -T - -cf - | tar -xf - -C "$WORK/head/src"
}

overlay_instruments() {
    # $1: 1 to put the working tree's bench into the base export, 0 to leave the base's own.
    local src="$WORK/head/src" dst="$WORK/base/src"
    cp -p "$src/examples/api_load_test.rs" "$dst/examples/api_load_test.rs"
    if [ "$1" = 1 ]; then
        cp -p "$src/benches/request_path.rs" "$dst/benches/request_path.rs"
        rm -rf "$dst/benches/support"
        [ ! -d "$src/benches/support" ] || cp -Rp "$src/benches/support" "$dst/benches/support"
    fi
}

# ----------------------------------------------------------------------------------------------
# Build
# ----------------------------------------------------------------------------------------------
bench_exe() { cat "$WORK/$1/bench-exe"; }

build_bench() {
    # $1: base|head. Records the bench executable's path in <work>/<ref>/bench-exe.
    local ref="$1" src="$WORK/$1/src"
    (
        cd "$src"
        CARGO_TARGET_DIR="$WORK/$ref/target" \
            cargo bench --bench request_path --no-run --message-format=json \
            2>"$OUT/build-bench-$ref.log" |
            python3 -c '
import json, sys
exe = None
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == "request_path" and m.get("executable"):
        exe = m["executable"]
if not exe:
    sys.exit(1)
print(exe)
' >"$WORK/$ref/bench-exe"
    )
}

build_ref() {
    local ref="$1" src="$WORK/$1/src"
    log "building $ref: release pet_store"
    (
        cd "$src"
        CARGO_TARGET_DIR="$WORK/$ref/target" cargo build --release -p pet_store \
            >"$OUT/build-petstore-$ref.log" 2>&1
    ) || {
        tail -30 "$OUT/build-petstore-$ref.log" >&2
        exit 1
    }
    log "building $ref: request_path bench"
    build_bench "$ref"
}

BASE_BENCH="working tree's"
if [ "${PERF_SKIP_BUILD:-0}" != 1 ]; then
    log "exporting base $BASE_SHA and the working tree to $WORK"
    export_base
    export_head
    overlay_instruments 1
    build_ref head || {
        tail -30 "$OUT/build-bench-head.log" >&2
        exit 1
    }
    if ! build_ref base; then
        log "base does not build with the working tree's bench; using the base's own"
        export_base
        overlay_instruments 0
        BASE_BENCH="its own (the working tree's bench does not build against it)"
        build_ref base || {
            tail -30 "$OUT/build-bench-base.log" >&2
            exit 1
        }
    fi
    if [ "${PERF_SKIP_LOAD:-0}" != 1 ]; then
        log "building the load generator (examples/api_load_test.rs)"
        (
            cd "$WORK/head/src"
            CARGO_TARGET_DIR="$WORK/head/target" cargo build --release --example api_load_test \
                >"$OUT/build-goose.log" 2>&1
        ) || {
            tail -30 "$OUT/build-goose.log" >&2
            exit 1
        }
    fi
    printf '%s\n' "$BASE_BENCH" >"$WORK/base/bench-kind"
else
    BASE_BENCH="$(cat "$WORK/base/bench-kind" 2>/dev/null || echo unknown)"
fi

# ----------------------------------------------------------------------------------------------
# Is the machine quiet?
# ----------------------------------------------------------------------------------------------
busy() { ps -axo comm= | grep -E -c '(^|/)(rustc|cargo)$' || true; }
BUSY_START="$(busy)"
[ "$BUSY_START" = 0 ] || log "warning: $BUSY_START other cargo/rustc processes are running"

# ----------------------------------------------------------------------------------------------
# Gates 1, 2, 4: allocations, bytes, µs per request (interleaved base/head)
# ----------------------------------------------------------------------------------------------
config_env() {
    case "$1" in
    off) echo "BRRTR_BENCH_LOG=off" ;;
    otlp) echo "BRRTR_BENCH_OTEL=prod" ;;
    json_log) echo "BRRTR_BENCH_CONFIG=json_log" ;;
    *)
        log "unknown configuration $1"
        exit 2
        ;;
    esac
}

# Nothing measured inherits the caller's settings: every BRRTR_*, OTEL_* and RUST_LOG variable
# is removed (response validation, log level and filters, access log, span mode, exporter
# settings, the load generator's scope), then each run sets what its configuration needs.
SCRUB=()
while IFS='=' read -r name _; do
    case "$name" in
    BRRTR_* | OTEL_* | RUST_LOG) SCRUB+=(-u "$name") ;;
    esac
done < <(env)
clean_env() {
    env ${SCRUB[@]+"${SCRUB[@]}"} "$@"
}

# Counts first, in short runs: above 10,000 requests a second the JWT decision log drops events,
# which lowers secure_jwt's count with the request rate (see benches/request_path.rs).
for config in $CONFIGS; do
    for ref in base head; do
        log "request_path: $config $ref allocations (n = 1000 x 5)"
        clean_env "$(config_env "$config")" BRRTR_BENCH_N=1000 \
            "$(bench_exe "$ref")" --bench --no-bff \
            >"$OUT/alloc-$config-$ref.txt" 2>"$OUT/alloc-$config-$ref.err"
    done
done

for config in $CONFIGS; do
    for round in $(seq 1 "$ROUNDS"); do
        for ref in base head; do
            log "request_path: $config round $round $ref (n = $LAT_N x 5)"
            clean_env "$(config_env "$config")" BRRTR_BENCH_N="$LAT_N" \
                "$(bench_exe "$ref")" --bench --no-bff \
                >"$OUT/bench-$config-$ref-$round.txt" 2>"$OUT/bench-$config-$ref-$round.err"
        done
    done
done

# ----------------------------------------------------------------------------------------------
# Gate 3: by stage
# ----------------------------------------------------------------------------------------------
for config in $STAGE_CONFIGS; do
    for ref in base head; do
        log "by stage: $config $ref"
        clean_env "$(config_env "$config")" BRRTR_BENCH_SITES=1 BRRTR_BENCH_N=300 \
            "$(bench_exe "$ref")" --bench --no-bff --by-stage get_pet \
            >"$OUT/stage-$config-$ref.txt" 2>"$OUT/stage-$config-$ref.err" ||
            log "by-stage run failed for $config $ref"
    done
done

# ----------------------------------------------------------------------------------------------
# Gates 5, 6: load test, RSS
# ----------------------------------------------------------------------------------------------
PET_PID=""
stop_pet() {
    if [ -n "$PET_PID" ]; then
        kill "$PET_PID" 2>/dev/null || true
        wait "$PET_PID" 2>/dev/null || true
        PET_PID=""
    fi
}
trap stop_pet EXIT

start_pet() {
    # $1 ref, $2 config, $3 port
    local ref="$1" config="$2" port="$3"
    local -a tele
    case "$config" in
    off) tele=(RUST_LOG=off) ;;
    otlp) tele=(RUST_LOG=info OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:9) ;;
    json_log) tele=(RUST_LOG=info BRRTR_LOG_FORMAT=json) ;;
    esac
    # A listener already on the port would answer the health check below in the child's place.
    if curl -fs -o /dev/null "http://127.0.0.1:$port/health"; then
        log "port $port already answers /health: something else is listening (set PERF_PORT)"
        return 1
    fi
    cd "$WORK/$ref/src/examples/pet_store"
    # `env` directly, not through clean_env: `$!` must be the pet store itself (env execs it),
    # not a subshell around a function, or stop_pet and the RSS sampler would miss it.
    env ${SCRUB[@]+"${SCRUB[@]}"} BRRTR_LOCAL=1 PORT="$port" "${tele[@]}" \
        "$WORK/$ref/target/release/pet_store" \
        --spec doc/openapi.yaml --config config/config.yaml \
        --static-dir static_site --doc-dir doc --test-api-key test123 \
        >/dev/null 2>"$OUT/pet-$config-$ref.err" &
    PET_PID=$!
    cd "$ROOT"
    for _ in $(seq 1 100); do
        if ! kill -0 "$PET_PID" 2>/dev/null; then
            log "pet store ($ref, $config) exited before it was ready"
            tail -20 "$OUT/pet-$config-$ref.err" >&2
            PET_PID=""
            return 1
        fi
        if curl -fs -o /dev/null "http://127.0.0.1:$port/health"; then
            return 0
        fi
        sleep 0.1
    done
    log "pet store ($ref, $config) did not come up on port $port"
    tail -20 "$OUT/pet-$config-$ref.err" >&2
    return 1
}

sample_rss() {
    # $1 pid, $2 file: one RSS sample (KiB) per second while the process lives.
    while kill -0 "$1" 2>/dev/null; do
        ps -o rss= -p "$1" 2>/dev/null | tr -d ' ' >>"$2" || true
        sleep 1
    done
}

if [ "${PERF_SKIP_LOAD:-0}" != 1 ]; then
    ulimit -n 8192 2>/dev/null || true
    GOOSE="$WORK/head/target/release/examples/api_load_test"
    for config in $CONFIGS; do
        for round in $(seq 1 "$LOAD_ROUNDS"); do
            idx=0
            for ref in base head; do
                port=$((PORT + idx))
                idx=$((idx + 1))
                log "load: $config round $round $ref ($USERS users, $RUN_TIME)"
                start_pet "$ref" "$config" "$port"
                sample_rss "$PET_PID" "$OUT/rss-$config-$ref-$round.txt" &
                SAMPLER=$!
                clean_env RUST_LOG=warn "$GOOSE" --host "http://127.0.0.1:$port" \
                    --users "$USERS" --increase-rate "$USERS" --run-time "$RUN_TIME" \
                    --no-reset-metrics --report-file "$OUT/goose-$config-$ref-$round.json" \
                    >"$OUT/goose-$config-$ref-$round.txt" 2>&1 ||
                    log "goose exited non-zero ($config, $ref)"
                stop_pet
                wait "$SAMPLER" 2>/dev/null || true
                sleep 2
            done
        done
    done
fi
BUSY_END="$(busy)"

# ----------------------------------------------------------------------------------------------
# Report
# ----------------------------------------------------------------------------------------------
export OUT CONFIGS STAGE_CONFIGS ROUNDS LOAD_ROUNDS LAT_N USERS RUN_TIME BASE_SHA HEAD_SHA DIRTY BASE_REF BASE_BENCH \
    BUSY_START BUSY_END
export PERF_SKIP_LOAD="${PERF_SKIP_LOAD:-0}"
export MACHINE="$(uname -sm), $(getconf _NPROCESSORS_ONLN 2>/dev/null || echo '?') cores, $(rustc --version)"
python3 - <<'PY'
import json, os, statistics

out = os.environ["OUT"]
configs = os.environ["CONFIGS"].split()
rounds = int(os.environ["ROUNDS"])
load_rounds = int(os.environ["LOAD_ROUNDS"])
titles = {"off": "telemetry off", "otlp": "OTLP (`BRRTR_BENCH_OTEL=prod`)", "json_log": "JSON log layer (default)"}


def bench(config, ref, rnd):
    # rnd None: the short counting run; otherwise a latency round.
    rows = {}
    name = f"alloc-{config}-{ref}" if rnd is None else f"bench-{config}-{ref}-{rnd}"
    try:
        for line in open(f"{out}/{name}.txt"):
            if line.startswith("JSON "):
                r = json.loads(line[5:])
                rows[r["scenario"]] = r
    except OSError:
        pass
    return rows


def pct(before, after):
    if not before:
        return "n/a"
    return f"{100.0 * (after - before) / before:+.1f}%"


def num(x, digits=0):
    return f"{x:,.{digits}f}"


def delta(before, after, digits=1):
    d = after - before
    if abs(d) < 0.5 * 10 ** -digits:
        d = 0.0
    return f"{d:+,.{digits}f}"


print(f"Base `{os.environ['BASE_SHA'][:9]}` (`{os.environ['BASE_REF']}`), head `{os.environ['HEAD_SHA'][:9]}`{os.environ['DIRTY']}. "
      f"{os.environ['MACHINE']}. Bench harness for the base: {os.environ['BASE_BENCH']}.")
busy = (os.environ["BUSY_START"], os.environ["BUSY_END"])
if busy != ("0", "0"):
    print(f"\n**The machine was not quiet:** {busy[0]} other cargo/rustc processes at the start, {busy[1]} at the end. "
          "Read the time, throughput and RSS figures with that in mind; allocation counts are exact either way.")
print()

# Gates 1, 2, 4 (µs)
for config in configs:
    runs = {ref: [bench(config, ref, r) for r in range(1, rounds + 1)] for ref in ("base", "head")}
    counts = {ref: bench(config, ref, None) for ref in ("base", "head")}
    scenarios = list(counts["head"].keys()) or list(counts["base"].keys())
    print(f"### Allocations, bytes and latency per request: {titles[config]}\n")
    print(f"Allocations and bytes from n = 1,000 x 5; µs per request from n = {int(os.environ['LAT_N']):,} x 5, base and head interleaved.\n")
    head = "| Scenario | Allocs before | after | Δ | Bytes before | after | Δ |"
    sep = "|---|---:|---:|---:|---:|---:|---:|"
    for r in range(1, rounds + 1):
        head += f" µs r{r} before | after | Δ |"
        sep += "---:|---:|---:|"
    head += " ≥64 KiB allocs before | after |"
    sep += "---:|---:|"
    print(head)
    print(sep)
    for sc in scenarios:
        b0, h0 = counts["base"].get(sc), counts["head"].get(sc)
        if not b0 or not h0:
            continue
        line = (f"| `{sc}` | {num(b0['allocs_per_req'], 1)} | {num(h0['allocs_per_req'], 1)} | "
                f"{delta(b0['allocs_per_req'], h0['allocs_per_req'])} | {num(b0['bytes_per_req'])} | {num(h0['bytes_per_req'])} | "
                f"{delta(b0['bytes_per_req'], h0['bytes_per_req'], 0)} |")
        for r in range(rounds):
            b, h = runs["base"][r].get(sc), runs["head"][r].get(sc)
            if b and h:
                line += f" {b['us_per_req']:.2f} | {h['us_per_req']:.2f} | {pct(b['us_per_req'], h['us_per_req'])} |"
            else:
                line += " n/a | n/a | n/a |"
        line += f" {b0['large_per_req']:.3f} | {h0['large_per_req']:.3f} |"
        print(line)
    print()

# Gate 3
def stages(config, ref):
    rows, total = {}, None
    try:
        for line in open(f"{out}/stage-{config}-{ref}.txt"):
            if line.startswith("STAGE "):
                r = json.loads(line[6:])
                rows[r["stage"]] = r
            elif line.startswith("JSON "):
                total = json.loads(line[5:])["allocs_per_req"]
    except OSError:
        pass
    return rows, total


for config in os.environ["STAGE_CONFIGS"].split():
    (bs, bt), (hs, ht) = stages(config, "base"), stages(config, "head")
    print(f"### Allocations by stage (`get_pet`, {titles[config]}, `BRRTR_BENCH_SITES=1`, n = 300)\n")
    if hs and bs:
        print("| Stage | Before | After | Δ |")
        print("|---|---:|---:|---:|")
        for name in hs:
            b, h = bs.get(name, {}).get("allocs_per_req", 0.0), hs[name]["allocs_per_req"]
            print(f"| {name} | {b:.1f} | {h:.1f} | {delta(b, h)} |")
        print(f"| **total** | **{bt:.1f}** | **{ht:.1f}** | **{delta(bt, ht)}** |")
    elif hs:
        if os.environ["BASE_BENCH"].startswith("its own"):
            print("The base was measured with its own bench, which has no by-stage table. After only:\n")
        else:
            print(f"The base's by-stage run failed or printed no table (see `stage-{config}-base.err` in the raw output). After only:\n")
        print("| Stage | After |")
        print("|---|---:|")
        for name in hs:
            print(f"| {name} | {hs[name]['allocs_per_req']:.1f} |")
        print(f"| **total** | **{ht:.1f}** |")
    else:
        print("not measured")
    print()

# Gates 5, 6
def goose(config, ref, rnd):
    # Goose's JSON report: the "Aggregated" rows of the request and response-time tables.
    try:
        report = json.load(open(f"{out}/goose-{config}-{ref}-{rnd}.json"))
    except (OSError, ValueError):
        return None
    m = {}
    for row in report.get("raw_request_metrics", []):
        if row.get("name") == "Aggregated":
            m["requests"] = row["number_of_requests"]
            m["failures"] = row["number_of_failures"]
            m["rps"] = row["requests_per_second"]
            m["avg"] = row["response_time_average"]
    for row in report.get("raw_response_metrics", []):
        if row.get("name") == "Aggregated":
            m["p50"] = row["percentile_50"]
            m["p99"] = row["percentile_99"]
    try:
        rss = [int(x) for x in open(f"{out}/rss-{config}-{ref}-{rnd}.txt").read().split() if x.isdigit()]
    except OSError:
        rss = []
    if rss:
        m["peak"] = max(rss) / 1024.0
        m["steady"] = statistics.median(rss[len(rss) // 2:]) / 1024.0
    return m if "rps" in m else None


if os.environ["PERF_SKIP_LOAD"] != "1":
    print(f"### Load test: Goose `examples/api_load_test.rs`, {os.environ['USERS']} users, {os.environ['RUN_TIME']}, release pet store\n")
    print("Goose times requests in whole milliseconds. RSS is `ps` sampled once a second: peak, and steady as the median of the second half of the run.\n")
    print("| Configuration | Round | Req/s before | after | Δ | Failures before | after | Avg ms before | after | p50 ms before | after | p99 ms before | after | Peak RSS MiB before | after | Δ | Steady RSS MiB before | after | Δ |")
    print("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
    for config in configs:
        for rnd in range(1, load_rounds + 1):
            b, h = goose(config, "base", rnd), goose(config, "head", rnd)
            if not b or not h:
                print(f"| {titles[config]} | {rnd} | not measured |")
                continue
            g = lambda d, k, f="{:.0f}": f.format(d[k]) if k in d else "n/a"
            print(f"| {titles[config]} | {rnd} | {num(b['rps'])} | {num(h['rps'])} | {pct(b['rps'], h['rps'])} | "
                  f"{b['failures']} | {h['failures']} | {g(b, 'avg', '{:.2f}')} | {g(h, 'avg', '{:.2f}')} | "
                  f"{g(b, 'p50')} | {g(h, 'p50')} | {g(b, 'p99')} | {g(h, 'p99')} | "
                  f"{g(b, 'peak', '{:.1f}')} | {g(h, 'peak', '{:.1f}')} | {pct(b.get('peak'), h.get('peak', 0))} | "
                  f"{g(b, 'steady', '{:.1f}')} | {g(h, 'steady', '{:.1f}')} | {pct(b.get('steady'), h.get('steady', 0))} |")
    print()
PY
log "raw output: $OUT"
