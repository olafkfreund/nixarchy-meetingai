#!/usr/bin/env bash
# Runs harness-settings.qml with real key presses (wtype) on the headless screen: the Meetings tab, the settings in
# groups and the fade (#255).
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
tree=${OMARCHY_SHELL_TREE:?run it in the dev shell: nix develop .#shell}
unset MEETINGAI_ON_DESKTOP
work=$(mktemp -d /tmp/nm.XXXX)   # short: unix socket paths cap at 108 bytes
trap 'kill $(jobs -p) 2>/dev/null || true; chmod -R u+w "$work"; rm -rf "$work"' EXIT
. "$here/tests/headless.sh"
[ "$HEADLESS" = 1 ] || { echo "FAIL (settings): key presses only go to the headless screen" >&2; exit 1; }
mkdir "$work/cfg"
cp -rs "$tree"/* "$work/cfg/"
rm -f "$work/cfg/shell.qml"
for f in "$here"/*.qml; do ln -s "$f" "$work/cfg/$(basename "$f")"; done
ln -s "$here/tests/harness-settings.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/fake.log" --library &
fake=$!
sleep 0.5
: > "$work/out"
timeout 40 quickshell -p "$work/cfg" >> "$work/out" 2>&1 &
qs=$!
done_n=0
while kill -0 "$qs" 2>/dev/null; do
    mapfile -t todo < <(grep -a 'DO ' "$work/out" | sed 's/.*DO //' | tail -n +$((done_n + 1)))
    for t in "${todo[@]}"; do
        done_n=$((done_n + 1))
        case $t in   # -s: a new virtual keyboard loses a key that comes at once
            "key "*) wtype -s 120 -k "${t#key }" ;;
        esac
    done
    sleep 0.05
done
wait "$qs" || true
python3 - "$work/out" "$work/fake.log" <<'PY'
import json, re, sys
text = open(sys.argv[1], errors="replace").read()
errors = [l for l in text.splitlines() if re.search(r"ERROR|\.qml:\d+|Binding loop|TypeError|ReferenceError", l) and "SETTINGS" not in l]
line = next((l for l in text.splitlines() if "SETTINGS {" in l), None)
if line is None:
    sys.exit("FAIL (settings): no result\n" + text[-2500:])
d = json.loads(line[line.index("SETTINGS {") + 9:])
want = {"tab": "Meetings", "noRestore": True, "opened": "2,1,2,1,2", "refused": True,
        "headings": "Models|Answers and help|Recording|Speech to text|Your voice|Export|AI agents|Window|Other",
        "twice": "", "noRow": "", "controls": "1,1,1,1,1,1,1,1,1,1,1", "other": "not_sorted_yet",
        "byLabel": "mcp_allow_record", "byLabelHeads": "AI agents", "byControl": "", "byControlHeads": "Window", "byControlShown": True, "none": True, "allBack": True,
        "scrolled": True, "switched": True, "focusKept": True, "placeKept": True,
        "follows": "no", "draftKept": "sv", "draftSaved": "sv", "refusedBack": "24", "followsAgain": "48", "blurKeeps": "da",
        "fades": True, "fadeSeen": True, "fadePlace": 1, "noRefade": 1, "takenUp": 1, "openFades": True, "libraryFades": True, "byKeyHeads": "Your voice", "normalized": "60,60", "panelFades": True, "panelPlace": 1, "sweepMoves": True,
        "appStill": "1,1,true", "desktopStill": "1,1,true"}
bad = [f"{k}: want {v!r}, got {d.get(k)!r}" for k, v in want.items() if d.get(k) != v]
ids = re.findall(r"restore id=(\w+)", open(sys.argv[2]).read())
if ids != ["2", "1", "2", "1", "2", "gone"]:
    bad.append(f"the daemon was asked for {ids}")
bad += errors[:5] + [f"threw: {e}" for e in d.get("threw", [])]
if bad:
    sys.exit("FAIL (settings):\n  " + "\n  ".join(bad))
PY
echo "settings ok"
