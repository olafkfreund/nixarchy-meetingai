#!/usr/bin/env bash
# Runs harness-states.qml with real key presses (wtype) on the headless screen, and checks what it saw (#253).
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
tree=${OMARCHY_SHELL_TREE:?run it in the dev shell: nix develop .#shell}
unset MEETINGAI_ON_DESKTOP
work=$(mktemp -d /tmp/nm.XXXX)   # short: unix socket paths cap at 108 bytes
trap 'kill $(jobs -p) 2>/dev/null || true; chmod -R u+w "$work"; rm -rf "$work"' EXIT
. "$here/tests/headless.sh"
[ "$HEADLESS" = 1 ] || { echo "FAIL (states): key presses only go to the headless screen" >&2; exit 1; }
mkdir "$work/cfg"
cp -rs "$tree"/* "$work/cfg/"
rm -f "$work/cfg/shell.qml"
for f in "$here"/*.qml; do ln -s "$f" "$work/cfg/$(basename "$f")"; done
ln -s "$here/tests/harness-states.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/fake.log" --interviewer --library &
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
            "type "*) wtype -s 120 "${t#type }" ;;
            "key "*) wtype -s 120 -k "${t#key }" ;;
            # one keyboard for both halves: the window loses its focus, and the note is saved, when wtype ends
            note) wtype -s 120 half -s 850 " done" -s 900 & ;;
            empty) wtype -s 120 -M ctrl a -m ctrl -k BackSpace ;;
            stop) kill "$fake" ;;
        esac
    done
    sleep 0.05
done
wait "$qs" || true
python3 - "$work/out" "$work/fake.log" <<'PY'
import json, re, sys
text = open(sys.argv[1], errors="replace").read()
errors = [l for l in text.splitlines() if re.search(r"ERROR|\.qml:\d+|Binding loop|TypeError|ReferenceError", l) and "STATES" not in l]
line = next((l for l in text.splitlines() if "STATES {" in l), None)
if line is None:
    sys.exit("FAIL (states): no result\n" + text[-2500:])
d = json.loads(line[line.index("STATES ") + 7:])
want = {"digits": "2027", "third": "3", "second": True, "sheetClosed": True, "hintFits": True,
        "words": "Not recording,Listening,Waiting,Writing,Ready,Failed", "errorMark": True, "plainMark": False,
        "icons": "1,1", "meterMoves": True, "meterFlat": True, "barClear": True, "bubbles": True, "reviewed": True, "recount": True, "noteMark": True, "behind": "half a question|true|true", "digitBehind": True, "refused": True, "kept": "mine", "awayRetry": True, "noteHidden": True,
        "typed": "half", "survived": "half done", "unsent": "", "saved": "half done", "cleared": "", "rowInset": True, "boxInside": True,
        "away": "Not connected", "awayCard": False, "awayPress": False, "awayTwice": False, "awaySays": True}
bad = [f"{k}: want {v!r}, got {d.get(k)!r}" for k, v in want.items() if d.get(k) != v]
if "F1" not in d.get("sheet", "") or "F1" not in d.get("hint", ""):
    bad.append(f"F1 is not shown: hint {d.get('hint')!r}, sheet {d.get('sheet')!r}")
sent = re.findall(r"^questions\.update$", open(sys.argv[2]).read(), re.M)
if len(sent) != 3:   # the typed note, the cleared one and the refused one, each once
    bad.append(f"questions.update was sent {len(sent)} times: {sent}")
bad += errors[:5]
print("states:", d.get("boxEdge"), "|", d.get("barAt"))
if bad:
    sys.exit("FAIL (states):\n  " + "\n  ".join(bad))
PY
echo "states ok"
