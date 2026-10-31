#!/bin/bash
# #735/#632: N concurrent copies of the catalog lib test binary, ROUNDS times; counts the failures of each test.
# Usage: loadrun.sh <test-exe> <copies> <rounds> <label>
EXE="$1"; N="$2"; R="$3"; L="$4"
OUT=/c/Users/jw/AppData/Local/Temp/idleck-$L
rm -rf "$OUT"; mkdir -p "$OUT"
for r in $(seq 1 $R); do
  for i in $(seq 1 $N); do
    "$EXE" > "$OUT/r${r}_${i}.txt" 2>&1 &
  done
  wait
done
echo "== $L: $((N*R)) full runs"
echo "runs with no result line: $(grep -L '^test result' $OUT/*.txt | wc -l)"
echo "runs with a failure: $(grep -l 'FAILED' $OUT/*.txt | wc -l)"
grep -h '\.\.\. FAILED' $OUT/*.txt | sort | uniq -c
grep -h -A3 'panicked at' $OUT/*.txt | grep -h 'left\|right\|never\|still' | head -8
