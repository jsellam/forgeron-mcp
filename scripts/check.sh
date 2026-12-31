#!/bin/bash
# The workspace's tests, faster than `cargo test --workspace`: build every test binary,
# then run 4 at a time, each from its own crate's folder. Those of fm-cli run last, one at
# a time: its daemon tests time real calls, which the other binaries' load would slow down.
# Doctests are not run (there are none). Logs are removed on success and kept on failure.
# Exit code: 0 if all passed.
set -o pipefail
cd "$(git rev-parse --show-toplevel)" || exit 1
export OUT=$(mktemp -d)

cargo test --workspace --no-run --message-format=json-render-diagnostics 2>"$OUT/build" |
  python3 -I -c '
import json, sys, os
for l in sys.stdin:
    m = json.loads(l)
    if m.get("reason") == "compiler-artifact" and m["profile"]["test"] and m.get("executable"):
        print(os.path.dirname(m["manifest_path"]) + "|" + m["executable"])' >"$OUT/bins" ||
  { tail -40 "$OUT/build"; echo "build failed, full log: $OUT/build"; exit 1; }

one() {
  x="${1#*|}"
  l="$OUT/$(basename "$x").log"
  cd "${1%%|*}" && "$x" >"$l" 2>&1 || { echo "FAILED $x"; tail -40 "$l"; return 1; }
}
export -f one
# run N: the binaries listed on stdin, N at a time.
# NUL separated: BSD xargs silently skips long -I replacements.
run() { tr '\n' '\0' | xargs -0 -n 1 -P "$1" bash -c 'one "$1"' _; }
rc=0
sed '/\/fm-cli|/d' "$OUT/bins" | run 4 || rc=1
sed -n '/\/fm-cli|/p' "$OUT/bins" | run 1 || rc=1

echo "$(($(wc -l <"$OUT/bins"))) binaries, $(cat "$OUT"/*.log |
  awk '/^test result/ {n+=$4; f+=$6} END {print n+0 " passed, " f+0 " failed"}')"
if [ $rc -eq 0 ]; then rm -rf "$OUT"; else echo "logs kept in $OUT"; fi
exit $rc
