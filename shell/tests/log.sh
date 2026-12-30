#!/usr/bin/env bash
# Runs harness-log.qml on the headless screen: the transcript as a log, the status line and the least heights (#254).
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
tree=${OMARCHY_SHELL_TREE:?run it in the dev shell: nix develop .#shell}
unset MEETINGAI_ON_DESKTOP
work=$(mktemp -d /tmp/nm.XXXX)   # short: unix socket paths cap at 108 bytes
trap 'kill $(jobs -p) 2>/dev/null || true; chmod -R u+w "$work"; rm -rf "$work"' EXIT
. "$here/tests/headless.sh"
mkdir "$work/cfg"
cp -rs "$tree"/* "$work/cfg/"
rm -f "$work/cfg/shell.qml"
for f in "$here"/*.qml; do ln -s "$f" "$work/cfg/$(basename "$f")"; done
ln -s "$here/tests/harness-log.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/fake.log" --team-answer &
fake=$!
sleep 0.5
timeout 40 quickshell -p "$work/cfg" > "$work/out" 2>&1 || true
python3 - "$work/out" <<'PY'
import json, re, sys
text = open(sys.argv[1], errors="replace").read()
errors = [l for l in text.splitlines() if re.search(r"ERROR|\.qml:\d+|Binding loop|TypeError|ReferenceError", l) and "LOG {" not in l]
line = next((l for l in text.splitlines() if "LOG {" in l), None)
if line is None:
    sys.exit("FAIL (log): no result\n" + text[-2500:])
d = json.loads(line[line.index("LOG {") + 4:])
want = {"rows": 6, "names": "Priya|You|Room|You asked|Maximiliana Featherstonehaugh|Them", "times": "0:12|1:05|1:10|1:01:40|1:01:45",
        "nameEdges": 1, "textEdges": 1, "timeEdges": 1, "textRight": True, "level": True, "longCut": True, "marks": "1,1,1", "notice": True,
        "keys1": "1 ask next|Esc close|F1 all keys", "keys2": "1-2 ask next|Esc close|F1 all keys", "keys3": "1-3 ask next|Esc close|F1 all keys",
        "keysQuote": "Esc close|F1 all keys", "keysCapture": "Esc close|F1 all keys", "keysLibrary": "Esc close|F1 all keys", "libraryState": True,
        "askRow": 1, "state": "Ready", "model": "claude-sub sonnet", "once": "1,1,1,1", "time": True, "spoken": True, "failed": "Failed1",
        "actions": True, "finishing": True, "flash": 1, "timesWhole": True, "wide": True, "wideSmall": True, "foldedAbove": True, "beside160": True, "unfolded100": True, "smallest": True, "keysCorrect": "Esc close|F1 all keys", "keysPicker": "", "stateSmall": True}
bad = [f"{k}: want {v!r}, got {d.get(k)!r}" for k, v in want.items() if d.get(k) != v]
edges = d.get("edges", "").split(",")
if len(edges) != 5 or len(set(edges)) != 1:
    bad.append(f"notice, log, NOW, Ask next and status line must start at one edge: {edges}")
if "F1" not in d.get("keysSmall", ""):
    bad.append(f"the small window lost F1: {d.get('keysSmall')!r}")
if len(d["least"]) != 24:
    bad.append(f"24 size checks expected, got {len(d['least'])}")
bad += [f"{k}: {v}" for k, v in d["least"].items() if v is not True]
bad += errors[:5]
print("log:", d["folds"], "|", d.get("keysSmall"))
if bad:
    sys.exit("FAIL (log):\n  " + "\n  ".join(bad))
PY
echo "log ok"
