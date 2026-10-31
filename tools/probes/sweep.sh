#!/bin/bash
# Flake sweep (board 2109): every test binary of the workspace, COPIES copies at once, ROUNDS rounds, from its own crate's folder
# (as cargo test runs it). Stops at once if Storylight is running (JW's session comes first). Usage: sweep.sh <list of exe paths, one a line, relative to the worktree> <out dir> [copies] [rounds] [only-name-substring...]
LIST="$1"; OUT="$2"; N="${3:-8}"; R="${4:-3}"; shift 4
mkdir -p "$OUT"
ROOT=$PWD
dir_of() {
  case "$1" in
    storylight_bus) echo crates/bus;; storylight_catalog) echo crates/catalog;; storylight_devtools|storylight_dev_mcp|registration|server) echo crates/devtools;;
    storylight_flight) echo crates/flight;; storylight_grade) echo crates/grade;; storylight_ingest|capture_drift) echo crates/ingest;;
    storylight_library) echo crates/library;; storylight_metrics) echo crates/metrics;; storylight_pipeline) echo crates/pipeline;;
    storylight_vision) echo crates/vision;; storylight_mcp) echo crates/mcp-proxy;; slcli) echo crates/cli;; storylight) echo app/src-tauri;;
    *) echo crates/catalog;;
  esac
}
while read -r rel; do
  exe="$ROOT/$rel"; base=$(basename "$exe" .exe); name=${base%-*}
  case "$name" in decode_stages|storylight_dev_mcp) continue;; esac
  if [ $# -gt 0 ]; then keep=0; for k in "$@"; do [[ "$name" == *"$k"* ]] && keep=1; done; [ $keep = 1 ] || continue; fi
  if tasklist 2>/dev/null | grep -qi "storylight.exe"; then echo "STOP: Storylight is running before $name" | tee -a "$OUT/summary.txt"; exit 3; fi
  d="$ROOT/$(dir_of "$name")"
  fails=0; nores=0
  for r in $(seq 1 $R); do
    for i in $(seq 1 $N); do
      ( cd "$d" && STORYLIGHT_REQUIRE_GPU=1 "$exe" > "$OUT/${name}_r${r}_${i}.txt" 2>&1 ) &
    done
    wait
  done
  f=$(grep -l 'FAILED' "$OUT/${name}_r"*.txt 2>/dev/null | wc -l)
  nr=$(grep -L '^test result' "$OUT/${name}_r"*.txt 2>/dev/null | wc -l)
  echo "$name: $((N*R)) runs, $f with a failed test, $nr without a result" | tee -a "$OUT/summary.txt"
  grep -h '\.\.\. FAILED' "$OUT/${name}_r"*.txt 2>/dev/null | sort | uniq -c | sed 's/^/    /' | tee -a "$OUT/summary.txt"
done < "$LIST"
