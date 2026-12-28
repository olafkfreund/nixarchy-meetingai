#!/usr/bin/env bash
# Smoke test: run the plugin against fake-daemon.py inside a real quickshell
# for 9 s, fail on any QML error, and check the call-offer logic both ways.
# Needs a running Wayland session (the overlay is a layer-shell window).
set -euo pipefail
# QML problems show as warnings on stdout or stderr: a binding loop, a TypeError, a ReferenceError, any file.qml:line
qml_bad='ERROR|\.qml:[0-9]+|Binding loop|TypeError|ReferenceError|RangeError'

here=$(cd "$(dirname "$0")/.." && pwd)
# #162: every file or folder picker reports its visibility under its own name, so the overlay can
# go below it while it is open. A new picker must be wired here and in Overlay.qml.
python3 - "$here" <<'PY'
import glob, re, sys
names = {"attach", "profileAttach", "profileFolder", "exportFolder", "exportPrompt"}
blocks = []
for path in sorted(glob.glob(sys.argv[1] + "/*.qml")):
    # comments do not count: a commented-out handler must fail
    text = re.sub(r"//[^\n]*", "", open(path).read())
    for m in re.finditer(r"\b(FileDialog|FolderDialog) \{", text):
        depth, i = 0, m.end() - 1
        while True:
            depth += {"{": 1, "}": -1}.get(text[i], 0)
            if depth == 0:
                break
            i += 1
        blocks.append((path.rsplit("/", 1)[-1], text[m.start():i + 1]))
seen = []
for where, body in blocks:
    # Overlay.qml's own dialog calls the overlay; the others emit their component's signal.
    reporter = "pickerSeen" if where == "Overlay.qml" else "pickerShown"
    m = re.search(r'(?m)^\s*onVisibleChanged:\s*root\.' + reporter + r'\("(\w+)",\s*visible\)', body)
    if not m or m.group(1) not in names:
        sys.exit(f"FAIL (pickers): a dialog in {where} does not report its visibility with root.{reporter} under a known name")
    seen.append(m.group(1))
if len(blocks) != 5 or set(seen) != names:
    sys.exit(f"FAIL (pickers): want the 5 named pickers once each, got {seen}")
print("pickers: 5 dialogs report their visibility")
PY
tree=${OMARCHY_SHELL_TREE:-/nix/store/gmshfnfmc8wrz4f85f49b3xx1j8a6v0l-nixarchy-omarchy-tree/shell}
work=$(mktemp -d /tmp/nm.XXXX)   # short: unix socket paths cap at 108 bytes
trap 'kill $(jobs -p) 2>/dev/null || true; chmod -R u+w "$work"; rm -rf "$work"' EXIT

# qs.Commons / qs.Ui come from the omarchy shell tree; our files sit beside them.
mkdir "$work/cfg"
cp -rs "$tree"/* "$work/cfg/"
rm -f "$work/cfg/shell.qml"
for f in "$here"/*.qml; do ln -s "$f" "$work/cfg/$(basename "$f")"; done
ln -s "$here/tests/geometry.js" "$work/cfg/geometry.js"
ln -s "$here/tests/harness.qml" "$work/cfg/shell.qml"

# notify-send stub: records the call, never blocks. notify.args keeps each argument (NUL-terminated, one \036 per call);
# it prints the action id in notify.action, if any (empty: dismissed), as notify-send -A does.
mkdir "$work/bin"
cat > "$work/bin/notify-send" <<STUB
#!/bin/sh
echo "\$@" >> "$work/notify.log"
for a in "\$@"; do printf '%s\\0' "\$a"; done >> "$work/notify.args"
printf '\\036' >> "$work/notify.args"
[ -f "$work/notify.action" ] && cat "$work/notify.action"
exit 0
STUB
chmod +x "$work/bin/notify-send"

# The Wayland socket lives in the real runtime dir; the fake gets its own.
. "$(dirname "$0")/headless.sh"
export PATH="$work/bin:$PATH"

run() { # run <label> [--auto]
    local label=$1 auto=${2:-}
    export XDG_RUNTIME_DIR="$work/run-$label"
    mkdir -m 700 "$XDG_RUNTIME_DIR"
    : > "$work/$label.log"
    python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/$label.log" $auto &
    local fake=$!
    sleep 0.5
    timeout 9 quickshell -p "$work/cfg" > "$work/$label.out" 2> "$work/$label.err" || true &
    local qs=$!
    sleep 2.5
    # a manual meeting mode (active, call none) is no call; a call is: the service reacts to `call`
    echo "{\"active\":true,\"call\":\"call\",\"callApp\":\"Zoom\",\"callSince\":1,\"pid\":$$,\"updated\":$(date +%s%3N)}" > "$XDG_RUNTIME_DIR/meeting-mode.json"
    wait "$qs" || true
    kill "$fake" 2>/dev/null || true
    if grep -aE "$qml_bad" "$work/$label.err" "$work/$label.out"; then
        echo "FAIL ($label): QML errors above" >&2
        exit 1
    fi
    grep -q state.get "$work/$label.log" || { echo "FAIL ($label): never connected to the fake daemon" >&2; exit 1; }
}

run off
run auto --auto

# --drop: the daemon cuts the connection mid-answer. No QML error, a second state.get (the client
# reconnected), and every transcript row once (history replaces the transcript, it does not add to it).
ln -sf "$here/tests/harness-drop.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-drop"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/drop.log" --drop &
fake=$!
sleep 0.5
timeout 14 quickshell -p "$work/cfg" > "$work/drop.out" 2> "$work/drop.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/drop.err" "$work/drop.out"; then echo "FAIL (drop): QML errors above" >&2; exit 1; fi
[ "$(grep -c state.get "$work/drop.log")" -ge 2 ] || { echo "FAIL (drop): the client did not reconnect" >&2; exit 1; }
python3 - "$work/drop.out" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "DROP {" in l), None)
if line is None:
    sys.exit("FAIL (drop): no transcript dump")
d = json.loads(line[line.index("DROP ") + 5:])
rows = d["rows"]
# The daemon replays nothing: the client asks transcript.get and now.get, so the three spoken lines come back once
# and NOW holds the whole answer (the chunks sent while it was disconnected too), finished by the deltas after the reconnect.
want = ["system|Thanks for joining. Can you walk us through how you would design the ingestion pipeline?", "mic|Sure. I would start with an event queue in front of the workers so producers never block.", "system|Okay. And how would you handle a consumer that falls behind for an hour?"]
if rows != want:
    sys.exit(f"FAIL (drop): the transcript is not the stored lines, once (stale or duplicated rows): {rows}")
if not d["connected"] or d["answering"] or not d["now"].startswith("**Talking points**") or "Kafka docs" not in d["now"] or d["now"].count("Talking points") != 1:
    sys.exit(f"FAIL (drop): NOW is not the whole answer, once, after the reconnect: {d}")
print("drop: reconnected, the transcript and NOW were rebuilt from transcript.get and now.get")
PY

# --stale: the late tail of an earlier turn (delta, error, done) must not touch the turn that started after it.
ln -sf "$here/tests/harness-stale.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-stale"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/stale.log" --stale &
fake=$!
sleep 0.5
timeout 7 quickshell -p "$work/cfg" > "$work/stale.out" 2> "$work/stale.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/stale.err" "$work/stale.out"; then echo "FAIL (stale): QML errors above" >&2; exit 1; fi
python3 - "$work/stale.out" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "STALE {" in l), None)
if line is None:
    sys.exit("FAIL (stale): no dump")
d = json.loads(line[line.index("STALE ") + 6:])
if d["now"] != "NEW" or d["error"] != "":
    sys.exit(f"FAIL (stale): a late reply of an earlier turn reached NOW: {d}")
print("stale: replies of earlier turns are dropped")
PY

# --reask: connected mid-stream (now.turn unknown), the user asks; the late delta of the old turn
# arrives before answer.started and must neither take NOW nor land in the transcript.
ln -sf "$here/tests/harness-reask.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-reask"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/reask.log" --reask &
fake=$!
sleep 0.5
timeout 7 quickshell -p "$work/cfg" > "$work/reask.out" 2> "$work/reask.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/reask.err" "$work/reask.out"; then echo "FAIL (reask): QML errors above" >&2; exit 1; fi
python3 - "$work/reask.out" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "REASK {" in l), None)
if line is None:
    sys.exit("FAIL (reask): no dump")
d = json.loads(line[line.index("REASK ") + 6:])
if d["now"] != "NEW" or any("OLDTAIL" in r for r in d["rows"]):
    sys.exit(f"FAIL (reask): the old turn's late delta took the new question: {d}")
print("reask: a new question after a reconnect ignores the old turn's deltas")
PY

# Grounded answers, transcript search/jump, rename, stale notes and suggestions.
ln -sf "$here/tests/harness-grounded.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-grounded"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/grounded.log" --grounded &
fake=$!
sleep 0.5
timeout 45 quickshell -p "$work/cfg" > "$work/grounded.out" 2> "$work/grounded.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/grounded.err" "$work/grounded.out" | grep -av 'GEO {'; then echo "FAIL (grounded): QML errors above" >&2; exit 1; fi
python3 "$here/tests/check-geometry.py" "$work/grounded.out"
python3 - "$work/grounded.out" "$work/grounded.log" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "GROUNDED {" in l), None)
if line is None:
    sys.exit("FAIL (grounded): no harness dump")
d = json.loads(line[line.index("GROUNDED ") + 9:])
for key in ("bubbleStamp", "markersHidden", "noCitations", "archivedChips", "staleSuggestionHidden", "renamed", "namesChanged", "nowNamesChanged", "linesBox", "lineHits", "past", "flashed", "oldInView", "backButton", "latest", "notesStale", "otherMeeting"):
    if d.get(key) is not True:
        sys.exit(f"FAIL (grounded): {key}: {d}")
if d.get("lineChip") != "12:04 · Speaker 2" or d.get("notesChip") != "Notes · 10:00–15:12":
    sys.exit(f"FAIL (grounded): Based on chips or timestamps: {d}")
# #132: ask across meetings from the Library.
for key in ("searchStill", "askEnabled", "asking", "answer", "askCopied", "notesChipOpens", "closed", "reopenedUsable", "staleIgnored", "reasked", "askError", "scopeAll", "scopeSeries", "lineChipOpens"):
    if d.get(key) is not True:
        sys.exit(f"FAIL (grounded ask): {key}: {d}")
if d.get("askFrom") != "From 2 meetings · answered by claude-sub · cloud":
    sys.exit(f"FAIL (grounded ask): askFrom: {d.get('askFrom')!r}")
chips = d.get("askChips") or [None, None]
if not (str(chips[0]).startswith("Other meeting · ") and str(chips[1]).startswith("Fake standup · ") and str(chips[1]).endswith(" 1:01")):
    sys.exit(f"FAIL (grounded ask): chips: {chips}")
cmds = open(sys.argv[2]).read()
for cmd in ("transcript.search", "speakers.rename", "notes.get"):
    if cmd not in cmds:
        sys.exit(f"FAIL (grounded): daemon never received {cmd}")
asks = [l for l in cmds.splitlines() if "payload meetings.ask" in l]
if len(asks) != 5 or '"series": "s9"' not in asks[-1] or any('"series"' in l for l in asks[:-1]) or '"question": "migration detail"' not in asks[0]:
    sys.exit(f"FAIL (grounded ask): meetings.ask payloads: {asks}")
if cmds.count("transcript.get") < 3:
    sys.exit("FAIL (grounded): no around-window and latest fetch")
print("grounded: citations, search/jump, rename, stale state and geometry ok")
PY

# #197: images in model text are never loaded. The stub logs every path it is asked for.
ln -sf "$here/tests/harness-images.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-images"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 - "$work/images.port" "$work/images.log" <<'PY' &
import http.server, os, sys
class Stub(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with open(sys.argv[2], "a") as log:
            log.write(self.path + "\n")
        self.send_error(404)
    def log_message(self, *a):
        pass
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub)
open(sys.argv[2], "w").close()
with open(sys.argv[1] + ".new", "w") as f:
    f.write(str(server.server_port))
os.rename(sys.argv[1] + ".new", sys.argv[1])
server.serve_forever()
PY
stub=$!
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/images-daemon.log" --team --library &
fake=$!
for _ in $(seq 50); do [ -s "$work/images.port" ] && break; sleep 0.1; done
sleep 0.5
MEETINGAI_IMAGES="http://127.0.0.1:$(cat "$work/images.port")" MEETINGAI_IMAGES_SHOT="${IMAGES_SHOT:-$work/images}" \
    timeout 30 quickshell -p "$work/cfg" > "$work/images.out" 2> "$work/images.err" || true
kill "$fake" "$stub" 2>/dev/null || true
python3 - "$work/images.out" "$work/images.log" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "IMAGES {" in l), None)
if line is None:
    sys.exit("FAIL (images): no harness dump")
d = json.loads(line[line.index("IMAGES ") + 7:])
for view in ("now", "row", "recap", "notes", "ask"):
    if not d.get(view, {}).get("shown"):
        sys.exit(f"FAIL (images): the {view} text was not on screen: {d}")
    want = {f"https://example.com/{view}", f"https://example.com/auto-{view}"}
    if not want <= set(d[view]["links"]):
        sys.exit(f"FAIL (images): links in {view}: {d[view]['links']}")
if d.get("opened") != ["https://example.com/ok"] * 3:   # #216: once in each of now, row and ask
    sys.exit(f"FAIL (images): links opened from answers: {d.get('opened')}")
paths = sorted(set(open(sys.argv[2]).read().split()))
if "/control" not in paths:
    sys.exit(f"FAIL (images): the unprotected control did not load, so this proves nothing: {paths}")
if paths != ["/control"]:
    sys.exit(f"FAIL (images): model text loaded {paths}")
print("images: five views load nothing and keep their links; an answer opens only web addresses")
PY

# Library: selection, notes column states, late-reply guard, row menu, metadata, capHeadings and "no results".
ln -sf "$here/tests/harness-library.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-library"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/library.log" --library &
fake=$!
sleep 0.5
timeout 75 quickshell -p "$work/cfg" > "$work/library.out" 2> "$work/library.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/library.err" "$work/library.out" | grep -av 'GEO {'; then echo "FAIL (library): QML errors above" >&2; exit 1; fi
python3 "$here/tests/check-geometry.py" "$work/library.out"
python3 - "$work/library.out" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "LIBRARY {" in l), None)
if line is None:
    sys.exit("FAIL (library): no harness dump")
d = json.loads(line[line.index("LIBRARY ") + 8:])
bad = []
def want(key, val):
    if d.get(key) != val:
        bad.append(f"{key}: want {val!r}, got {d.get(key)!r}")
for key in ("rows", "recapShown", "recapNoHash", "selectedBar", "beforeBump", "reloaded", "chatHidesPane", "lateReplyHidden", "chatDelete", "chatNoExport", "noResults", "noBoxBefore", "sideBySide", "whenBelowTitle",
            "narrowListShown", "swapListHidden", "swapBack", "swapBoxShown", "backClosed", "backListShown", "backNothingToClose", "chatKeepsList", "chatNarrowEmpty", "escSwap", "escList", "escClose",
            "swapNoResultsHidden", "backFromSearch", "noResultsAfterBack", "restoreBtn", "wide@w1200x800@100", "wide@w1200x800@150", "wide@w760u@100", "wide@w760u@150", "exportShownNarrow"):
    want(key, True)
for key in ("wide@w759u@100", "wide@n520x420@100", "wide@l520x420@100", "wide@w759u@150", "wide@n520x420@150", "wide@l520x420@150"):
    want(key, False)   # the wide threshold is 760 units of content width, times the text size
for key in ("aboutKept", "briefUpdated", "duplicateRefused", "otherReplaced", "renameKept", "saveRefused", "typedOnKept",   # #207
            "promptKept", "switchEmptied", "recapArrived", "lateIgnored", "savedThenUpdated", "promptSaveRefused", "resetAsks", "resetCancelKept", "resetReplaced", "failedGetNotSavable",
            "errorCleared", "failedGetShown", "resetOtherKept"):
    want(key, True)
want("recapStored", "default recap prompt")
want("noResultsEarly", False)
want("emptyBefore", "Select a meeting to read its notes")
want("chatEmpty", "Chats have no notes. Use Restore to open this one.")
want("backSearch", "Fake")
for key in ("writeLabel", "excludeLabel", "gmailHint", "libFiledShown", "otherLeftAlone", "selectedRefreshed", "panelFiledShown"):
    want(key, True)   # #133: the switch's label, Filed in the Library and the items panel, live refresh
want("libFiledOpened", "https://example.test/issues/42")
want("panelFiledOpened", "https://example.test/issues/42")
want("loading", "Loading notes\u2026")
want("quickLoading", "Loading notes\u2026")
want("quickEmpty", "No notes yet for this meeting.")
want("standupMeta", "42 min \u00b7 412 lines")
want("quickMeta", "< 1 min \u00b7 3 lines")
if "Fake standup" not in d.get("title", ""):
    bad.append(f"title: {d.get('title')!r}")
if d.get("whenBefore", -1) < 0 or abs(d.get("whenBefore", -1) - d.get("whenAfter", -2)) > 0.5 or abs(d.get("whenYBefore", -1) - d.get("whenYAfter", -2)) > 0.5:
    bad.append(f"the date moved when the menu opened: {d.get('whenBefore')},{d.get('whenYBefore')} -> {d.get('whenAfter')},{d.get('whenYAfter')}")
caps = d.get("caps", "").split("\n")
for text in ("Title", "Sub", "A b", "C#"):
    h = "**" + text + "**"
    if caps.count(h) != 1:
        bad.append(f"capHeadings: want one {h!r}: {caps}")
        continue
    i = caps.index(h)
    if i == 0 or caps[i - 1] != "" or i + 1 >= len(caps) or caps[i + 1] != "":
        bad.append(f"capHeadings: {h!r} needs a blank line before and after: {caps}")
for kept in ("```", "# kept", "~~~", "# kept2"):
    if kept not in caps:
        bad.append(f"capHeadings: fence line {kept!r} must stay unchanged: {caps}")
if bad:
    for b in bad:
        print("FAIL (library):", b, file=sys.stderr)
    sys.exit(1)
print("library: selection, notes column and narrow swap, Escape, late reply, row menu, metadata, headings and no-results ok")
PY
grep -q "session.restore" "$work/library.log" || { echo "FAIL (library): Restore did not send session.restore" >&2; exit 1; }

# Series suggestion (#124): make, earlier count, Not now and reopen, Leave, the backfill payloads, join, and a late reply.
ln -sf "$here/tests/harness-series.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-series"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/series.log" --series-suggest &
fake=$!
sleep 0.5
timeout 30 quickshell -p "$work/cfg" > "$work/series.out" 2> "$work/series.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/series.err" "$work/series.out"; then echo "FAIL (series): QML errors above" >&2; exit 1; fi
python3 - "$work/series.out" "$work/series.log" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "SERIES {" in l), None)
if line is None:
    sys.exit("FAIL (series): no harness dump")
d = json.loads(line[line.index("SERIES ") + 7:])
want = {
    "make": "Make series \u201cFake standup\u201d", "earlier": "Also add 2 earlier meetings", "rowHiddenBefore": True,
    "notNow": True, "hiddenAfterNotNow": True, "backAfterReopen": True,
    "offerGone": True, "leftRowGone": True, "lateDropped": "Join \u201cQuick sync series\u201d",
}
bad = [f"{k}: want {v!r}, got {d.get(k)!r}" for k, v in want.items() if d.get(k) != v]
for k, label in (("joined", "Series: Fake standup"), ("joinRow", "Series: Quick sync series")):
    if not str(d.get(k, "")).startswith(label):
        bad.append(f"{k}: want {label!r}..., got {d.get(k)!r}")
accepts = [json.loads(l.split(" ", 2)[2]) for l in open(sys.argv[2]) if l.startswith("payload series.accept ")]
expect = [{"backfill": True, "meeting": "1"}, {"backfill": False, "meeting": "1"}, {"backfill": False, "meeting": "3", "series": "s9"}]
if accepts != expect:
    bad.append(f"series.accept payloads: want {expect}, got {accepts}")
leaves = [json.loads(l.split(" ", 2)[2]) for l in open(sys.argv[2]) if l.startswith("payload meetings.set_series ")]
if leaves != [{"meeting": "1", "series": None}] * 2:
    bad.append(f"meetings.set_series payloads: {leaves}")
if bad:
    for b in bad:
        print("FAIL (series):", b, file=sys.stderr)
    sys.exit(1)
print("series: make, earlier, Not now, reopen, Leave, backfill payloads, join and late reply ok")
PY

# Desktop polish (#127): copy buttons write the clipboard and show "Copied" for 1.5 s.
ln -sf "$here/tests/harness-desktop.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-desktop"
mkdir -m 700 "$XDG_RUNTIME_DIR"
export NOTIFY_ACTION_FILE="$work/notify.action"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/desktop.log" --desktop &
fake=$!
sleep 0.5
: > "$work/notify.args"
timeout 70 quickshell -p "$work/cfg" > "$work/desktop.out" 2> "$work/desktop.err" || true
kill "$fake" 2>/dev/null || true
rm -f "$work/notify.action"; unset NOTIFY_ACTION_FILE   # later scenarios: every notification is dismissed again
if grep -aE "$qml_bad" "$work/desktop.err" "$work/desktop.out"; then echo "FAIL (desktop): QML errors above" >&2; exit 1; fi
python3 - "$work/desktop.out" "$work/desktop.log" "$work/notify.args" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "DESKTOP {" in l), None)
if line is None:
    sys.exit("FAIL (desktop): no harness dump")
d = json.loads(line[line.index("DESKTOP ") + 8:])
want = {
    "answerCopyWhileStreaming": True, "answerClip": "Ship it **Thursday**.", "answerCopied": True, "answerReverted": True,
    "lineClip": "Ship the beta on Thursday", "lineCopied": True, "lineFeedbackVisible": True, "lineActionsClosed": True,
    "shortenedClip": "Full saved long line", "notesClip": "## Summary\nfake", "notesCopied": True, "notesReverted": True,
    "copyClip": "Invented recap body", "refusedClip": "Kept value",
    "summoned": ['{"meeting":"99"}', '{"meeting":"1"}'],
    "inhibitOffIdle": True, "inhibitOnRecording": True, "inhibitOffAfterStop": True,
}
# #138: the compact view. Moves and resizes go to the active view's keys only; reset clears only compact.
want.update({
    "compactOpen": {"compact": True, "opened": True, "header": True, "answer": True, "copied": True, "hidden": []},
    "compactSurface": {"anchors": [True, True, False, False], "sizeIsCard": True, "margins": True, "screen": True, "noFocus": True, "maskIsCard": True, "scrim": False, "topRight": True},
    "toggleFull": {"compact": False, "anchors": [True, True, True, True], "fillsScreen": True, "focus": True, "scrim": True, "button": True},
    "toggleBack": True, "answerKeeps": True, "meetingFull": True, "pickerFull": True,
})
# #130: the pre-meeting brief, from its notification, in every mode, its variants and what clears it.
want.update({
    "briefSeries": True, "briefInterviewer": True, "briefTeam": True, "briefClosed": True, "lateReplyIgnored": True,
    "briefOneOff": True, "briefNoHistory": True, "briefStale": True, "recordingClosesBrief": True, "noBriefWhileRecording": True,
    "summonedBrief": ['{"view":"brief","key":"k1"}'],
})
# #159: the compact meters and the frosted card.
want.update({
    "first": True, "meters": {"shown": True, "bars": [24, 24], "micVaries": True, "sysFlat": True, "frosted": True}, "room": True,
    "muted": True, "still": True, "refilled": True, "pausedFlat": True, "reopenedClear": True, "stopped": True, "fullAlpha": True,
    "closedOnce": True, "shellHide": True, "reopened": True,
    "pickLowered": True, "pickStillLow": True, "pickRestored": True, "pickCompactRecording": True, "compactFocusBack": True,
    "summonKeeps": True, "reopenClears": True, "lateCloseKeepsOther": True, "libraryShown": True,
})
# Draft in Gmail (#154): only for a finished follow-up email with gog ready.
want.update({k: True for k in ("draftHiddenWhileStreaming", "draftShown", "draftHiddenNotReady", "draftSaving",
                               "draftResult", "draftReverted", "draftAfterRebuild", "draftHiddenForPlain")})
# #187: options behind one button; compact is as tall as its answer.
want.update({k: True for k in ("seriesErrorClosed", "compactStrip", "compactPending", "compactGrows", "compactBottom")})
want["optionsToggle"] = "none meetingLanguage+seriesPick none"
bad = [f"{k}: want {v!r}, got {d.get(k)!r}" for k, v in want.items() if d.get(k) != v]
drafts = [l.strip() for l in open(sys.argv[2]) if l.startswith("payload gmail.draft ")]
if drafts != ['payload gmail.draft {"turn": 77}']:
    bad.append("gmail.draft payloads (one draft, for turn 77): " + repr(drafts))
if d.get("summonedAll", [])[-3:] != ['{"compact":true}'] * 3:
    bad.append(f"the compact key must summon with compact:true each time: {d.get('summonedAll')}")
gs, gc, gf, gr = d.get("geomStart", {}), d.get("geomCompact", {}), d.get("geomFull", {}), d.get("geomReset", {})
x, y, w, h = gs.get("geom", [0, 0, 0, 0])
if gs.get("compact") != [-1, -1, -1, -1] or gs.get("overlay") != [-1, -1, -1, -1]:
    bad.append(f"geometry must start at defaults: {gs}")
if d.get("geomMove") != [x - 40, y + 40, w, -1]:
    bad.append(f"a compact move must leave the stored height alone: {d.get('geomMove')}")
if d.get("geomWide") != [x - 40, y + 40, w + 20, 200]:
    bad.append(f"a compact width drag must leave the stored height alone: {d.get('geomWide')}")
if gc.get("compact") != [x - 40, y + 40, w + 20, d.get("shownH", 0) + 30] or gc.get("overlay") != [-1, -1, -1, -1]:
    bad.append(f"compact move (-40,+40), width (+20) and height (+30) must be saved to compact_* only: start {gs.get('geom')}, got {gc}")
fx, fy, fw, fh = d.get("fullStart", [0, 0, 0, 0])
if gf.get("overlay") != [fx - 30, fy - 20, fw + 60, fh] or gf.get("compact") != gc.get("compact"):
    bad.append(f"full move (-30,-20) and resize (+60) must be saved to overlay_* only: start {d.get('fullStart')}, got {gf}")
if d.get("geomRestored") != gc.get("compact"):
    bad.append(f"back in compact the compact rectangle returns: {d.get('geomRestored')} vs {gc.get('compact')}")
if gr.get("compact") != [-1, -1, -1, -1] or gr.get("overlay") != gf.get("overlay"):
    bad.append(f"the compact header's double-click must clear only compact_*: {gr}")
dlog_all = open(sys.argv[2]).read()
for k in "xywh":
    if dlog_all.count(f"settings.set compact_{k}") < 2 or dlog_all.count(f"settings.set overlay_{k}") < 1:
        bad.append(f"the daemon must receive compact_{k} (save and reset) and overlay_{k}")
if not str(d.get("openOutside", "")).startswith("this meeting"):
    bad.append(f"openOutside: want 'this meeting'..., got {d.get('openOutside')!r}")
# #146: Open with the Library already on Restore refreshes the list just before it asks for the notes.
dlog = [l.rstrip("\n") for l in open(sys.argv[2])]
last = max(i for i, l in enumerate(dlog[:len(dlog) - dlog[::-1].index("test.action") - 1]) if l == "notes.get")
if dlog[last - 1] != "session.list":
    bad.append(f"Open on an open Library must refresh session.list first, got {dlog[last - 1]!r}")
if not str(d.get("openListed", "")).startswith("Fake standup"):
    bad.append(f"openListed: want 'Fake standup'..., got {d.get('openListed')!r}")
# Each notify-send call, argument by argument: the title only, Copy only for local == false, nothing for
# non-final or failed notes, a plain notice for a refused Copy, and the single-action keep offer.
calls = [c.split("\0")[:-1] for c in open(sys.argv[3], "rb").read().decode().split("\x1e")[:-1]]
app = ["-a", "nixarchy-meetingai"]
both = app + ["-A", "open=Open", "-A", "copy=Copy summary", "-A", "no=Not now", "nixarchy-meetingai"]
open_only = app + ["-A", "open=Open", "-A", "no=Not now", "nixarchy-meetingai"]
expect = [
    both + ["Notes ready: Fake standup"],   # dismissed
    both + ["Notes ready: Fake standup"],   # Copy
    both + ["Notes ready: Fake standup"],   # Copy, refused
    app + ["nixarchy-meetingai", "These notes stay on this machine; nothing was copied."],
    open_only + ["Notes ready: Fake standup"],   # local: true
    open_only + ["Notes ready: Fake standup"],   # no local flag
    both + ["Notes ready"],                      # Open, outside session.list
    both + ["Notes ready: Fake standup"],        # Open, Library already open
    app + ["-A", "keep=Keep recording", "--", "nixarchy-meetingai", "Keep test"],
    app + ["-A", "keep_together=Keep as one", "-A", "no=Not now", "--", "nixarchy-meetingai", "Design review started. It will be saved as a separate meeting."],
    app + ["-A", "keep_together=Keep as one", "-A", "no=Not now", "--", "nixarchy-meetingai", "- Planning started. It will be saved as a separate meeting."],
]
import re
brief_calls = calls[len(expect):]
calls = calls[:len(expect)]
brief_args = app + ["-A", "brief=Open brief", "-A", "no=Not now", "nixarchy-meetingai"]
if len(brief_calls) != 2 or any(c[:-1] != brief_args or not re.fullmatch(r"A meeting starts at \d\d:\d\d", c[-1]) for c in brief_calls):
    bad.append(f"brief notifications: the time only, with Open brief: {brief_calls}")
if any(n in a for c in brief_calls for a in c for n in ("Weekly sync", "Dev One", "Intro call")):
    bad.append("a title or a name reached a brief notification")
if calls != expect:
    bad.append("notify-send calls:\n  want " + "\n       ".join(map(repr, expect)) + "\n  got  " + "\n       ".join(map(repr, calls)))
if any("Invented recap body" in a for c in calls for a in c):
    bad.append("notes text reached a notification")
log = open(sys.argv[2]).read().splitlines()
summaries = [l for l in log if l.startswith("payload notes.summary ")]
if summaries != ['payload notes.summary {"meeting": "1"}'] * 2:
    bad.append(f"notes.summary requests: {summaries}")
if not any(l.startswith("record.keep gen=42") for l in log):
    bad.append("the keep offer did not route to record.keep")
if [l for l in log if l.startswith("payload record.keep_together ")] != ["payload record.keep_together gen=8"]:
    bad.append("Keep as one did not send record.keep_together once with the offered gen")
asked = [l for l in log if l.startswith("payload brief.get ")]
if asked != [f'payload brief.get {{"key": "{k}"}}' for k in ("k1", "k1", "k2", "k3", "k4")]:
    bad.append(f"brief.get requests: {asked}")
if bad:
    for b in bad:
        print("FAIL (desktop):", b, file=sys.stderr)
    sys.exit(1)
print("desktop: copy answer, line, shortened line and notes; notes-ready dismiss, Copy, refused Copy, local flags, Open and keep routing; idle inhibit while recording; compact view, key, payloads and geometry ok")
PY

# Bar menu, status chips and key commands (#126): menu per state, plain Start, chip priority, answer-ready, the Library and
# the answer view, the failure texts in a notification, and a timer that stops while paused.
ln -sf "$here/tests/harness-bar.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-bar"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/bar.log" --bar &
fake=$!
sleep 0.5
timeout 30 quickshell -p "$work/cfg" > "$work/bar.out" 2> "$work/bar.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/bar.err" "$work/bar.out"; then echo "FAIL (bar): QML errors above" >&2; exit 1; fi
python3 - "$work/bar.out" "$work/bar.log" "$work/notify.log" "$here/BarWidget.qml" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "BAR {" in l), None)
if line is None:
    sys.exit("FAIL (bar): no harness dump")
d = json.loads(line[line.index("BAR ") + 4:])
idle = "Start recording|Open Meeting AI|Meetings|New|Quit Meeting AI…"
rec = "Stop recording|Pause|Open Meeting AI|Meetings|Quit Meeting AI…"
want = {
    "idleMenu": idle, "idleChip": "", "recMenu": rec, "recChip": "",
    "cloudChip": "Cloud", "micChip": "Mic off", "bothChip": "Mic + Sys off", "sysChip": "Sys off",
    "answerChip": "Answer ready", "unseen": True, "afterOpenChip": "Cloud", "unseenAfterOpen": False,
    "libraryAfterMeetings": True, "libraryAfterAsk": False, "libraryAgain": True, "libraryAfterCatchUp": False,
    "nowOpenAfterAsk": True, "nowOpenAfterCatchUp": True,
    "pausedChip": "Paused", "pausedMenu": rec.replace("Pause", "Resume"), "timerFrozen": True, "recFrozen": True,
    "resumedChip": "Cloud", "resumedMenu": rec, "stoppedMenu": idle,
    "menuConsentRan": "omarchy-shell meetingai show;", "menuOtherRan": "", "keyConsentOpened": True, "keyOtherOpened": False,
}
bad = [f"{k}: want {v!r}, got {d.get(k)!r}" for k, v in want.items() if d.get(k) != v]
log = [l.rstrip("\n") for l in open(sys.argv[2])]
def count(prefix):
    return sum(1 for l in log if l == prefix or l.startswith(prefix + " "))
if "record.start title= reason=user" not in log:
    bad.append(f"Start must send a plain record.start: {[l for l in log if l.startswith('record.start')]}")
if "record.stop reason=bar" not in log:
    bad.append("Stop recording must send record.stop with reason bar")
pauses = [json.loads(l.split(" ", 2)[2]) for l in log if l.startswith("payload record.pause ")]
if pauses != [{"on": True}, {"on": False}, {"on": True}]:
    bad.append(f"record.pause payloads: {pauses}")
# #146: Meetings opens the Library on the Restore tab it already has; each open must still reload the list.
def between(a, b):
    i = log.index(a); j = log.index(b, i + 1)
    return "session.list" in log[i:j]
if not between("test.answer_done", "chat.ask_recent") or not between("chat.ask_recent", "chat.catch_up"):
    bad.append("each Meetings must send session.list (#146)")
for cmd in ("chat.catch_up", "chat.ask_recent", "bookmark.now"):
    if count("payload " + cmd) != 2:
        bad.append(f"{cmd}: want 2 requests, got {count('payload ' + cmd)}")
notes = open(sys.argv[3], errors="replace").read()
for text in ("Bookmarked", "Nothing to catch up on yet", "Nothing has been said yet", "Not recording"):
    if text not in notes:
        bad.append(f"notification missing {text!r}: {notes!r}")
for text in ("menu consent reason", "menu local reason", "key consent reason", "key local reason"):
    if "nixarchy-meetingai " + text not in notes:
        bad.append(f"refused start not notified without its prefix: {text!r}: {notes!r}")
starts = [l for l in log if l.startswith("record.start")]
if starts != ["record.start title= reason=user"] * 5:
    bad.append(f"want 5 plain record.start requests (never new): {starts}")
if 'confirmText: "Quit"' not in open(sys.argv[4]).read():
    bad.append("the confirm button must read Quit")
if bad:
    for b in bad:
        print("FAIL (bar):", b, file=sys.stderr)
    sys.exit(1)
print("bar: menu per state, plain Start, chip priority, answer-ready, Library and answer view, errors and frozen timer ok")
PY

# --locked: settings fixed by Nix are never sent (live_provider is free and still is; a locked provider keeps its model), and the Settings page loads.
ln -sf "$here/tests/harness-locked.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-locked"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/locked.log" --locked &
fake=$!
sleep 0.5
timeout 6 quickshell -p "$work/cfg" > "$work/locked.out" 2> "$work/locked.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/locked.err" "$work/locked.out"; then echo "FAIL (locked): QML errors above" >&2; exit 1; fi
grep -q "settings.set live_provider" "$work/locked.log" || { echo "FAIL (locked): the free setting was not sent" >&2; exit 1; }
if grep -qE "settings.set (chat_provider|chat_model|meeting_mode|text_scale)" "$work/locked.log"; then echo "FAIL (locked): a setting fixed by Nix was sent" >&2; exit 1; fi
echo "locked: Nix-fixed settings are never sent"

# --voice: room rows from transcript.get, transcript.relabel and transcript.final, plus voice.* controls in Settings.
ln -sf "$here/tests/harness-voice.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-voice"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/voice.log" --voice &
fake=$!
sleep 0.5
timeout 7 quickshell -p "$work/cfg" > "$work/voice.out" 2> "$work/voice.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/voice.err" "$work/voice.out" | grep -avE 'GEO \{|VOICE[1-5] '; then echo "FAIL (voice): QML errors above" >&2; exit 1; fi
python3 "$here/tests/check-geometry.py" "$work/voice.out"
python3 - "$work/voice.out" "$work/voice.log" <<'PY'
import json, re, sys
out = open(sys.argv[1], errors="replace").read().splitlines()
cmds = open(sys.argv[2], errors="replace").read().splitlines()
v = {k: json.loads(next(l[l.index(k + " ") + len(k) + 1:] for l in out if (k + " {") in l)) for k in ("VOICE1", "VOICE2", "VOICE3", "VOICE4", "VOICE5")}
geos = {g["tag"]: g["items"] for g in (json.loads(l[l.index("GEO {") + 4:]) for l in out if "GEO {" in l)}
want_rows = [
    "room|Earlier room remark",
    "mic|My own first line",
    "room|Someone else in the room",
    "room|Direct room line",
]
if v["VOICE1"]["rows"] != want_rows:
    sys.exit(f"FAIL (voice): unexpected transcript rows: {v['VOICE1']['rows']}")
t_items = geos.get("transcript", [])
t_labels = [re.sub(r" · \d+:\d\d$", "", i["label"]) for i in t_items]   # bubble labels end in their m:ss time
for i, l in zip(t_items, t_labels):
    i["label"] = l
if t_labels.count("Room") != 3 or "You · Spoke" not in t_labels:
    sys.exit(f"FAIL (voice): Room / You · Spoke labels missing in transcript: {t_labels}")
room_xs = [i["x"] for i in t_items if i["label"] == "Room"]
you_xs = [i["x"] for i in t_items if i["label"] == "You · Spoke"]
if not room_xs or not you_xs or max(room_xs) >= min(you_xs):
    sys.exit(f"FAIL (voice): Room rows must be left-aligned like Them, not right-aligned like You: room={room_xs} you={you_xs}")
before = {i["n"]: i["label"] for i in geos.get("before-enroll", []) if i.get("n")}
if before.get("voiceStatus") != "Owner voice: not enrolled" or "The quick brown fox" not in before.get("voiceSentence", "") or before.get("voiceRecord") != "Record my voice" or before.get("voicePause") != "Pause check":
    sys.exit(f"FAIL (voice): initial Settings voice controls wrong: {before}")
if not v["VOICE2"]["voiceEnrolling"]:
    sys.exit(f"FAIL (voice): voiceEnrolling not set during voice.enroll: {v['VOICE2']}")
enrolled = {i["n"]: i["label"] for i in geos.get("enrolled", []) if i.get("n")}
if not v["VOICE3"]["voice"]["enrolled"] or v["VOICE3"]["voiceEnrolling"] or enrolled.get("voiceStatus") != "Owner voice: enrolled" or enrolled.get("voiceRecordAgain") != "Record again" or enrolled.get("voiceDelete") != "Delete":
    sys.exit(f"FAIL (voice): enrolled state wrong: {v['VOICE3']} {enrolled}")
paused = {i["n"]: i["label"] for i in geos.get("paused", []) if i.get("n")}
if not v["VOICE4"]["voice"]["paused"] or paused.get("voiceStatus") != "Owner voice: enrolled (check paused)":
    sys.exit(f"FAIL (voice): paused state wrong: {v['VOICE4']} {paused}")
if v["VOICE5"]["voice"]["enrolled"]:
    sys.exit(f"FAIL (voice): still enrolled after voice.delete: {v['VOICE5']}")
for need in ("voice.status", "voice.enroll", "settings.set voice_check_paused", "voice.delete"):
    if need not in cmds:
        sys.exit(f"FAIL (voice): daemon never received {need!r}: {cmds}")
print("voice: room rows (history, relabel, final) and voice controls verified")
PY

if grep -q record.start "$work/off.log"; then echo "FAIL: record.start sent with auto_record_on_call off" >&2; exit 1; fi
grep -q record.start "$work/auto.log" || { echo "FAIL: record.start not sent with auto_record_on_call on" >&2; exit 1; }
grep -q -- '-A take=' "$work/notify.log" || { echo "FAIL: no Take notes offer with the setting off" >&2; exit 1; }

# preset picker: add -> test connection -> save -> use for chat -> edit (password field, empty key) -> remove (confirm dialog)
cat > "$work/harness-preset.qml" <<'QML'
import QtQuick
import Quickshell

ShellRoot {
    id: root
    property int phase: 0
    property var out: ({})

    function find(it, name, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.objectName === name) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = find(kids[i], name, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function findAny(it, name, depth) {
        if (!it || (depth || 0) > 60) return null;
        if (it.objectName === name) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = findAny(kids[i], name, (depth || 0) + 1); if (f) return f; }
        return null;
    }

    function findAll(it, name, out, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return out;
        if (it.objectName === name) out.push(it);
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) findAll(kids[i], name, out, (depth || 0) + 1);
        return out;
    }

    Overlay {
        id: overlay
        Component.onCompleted: { overlay.open("{}"); overlay.showLibrary("providers"); }
    }

    Timer {
        interval: 450; repeat: true; running: true
        onTriggered: {
            var card = overlay.geometryRoot();
            root.phase += 1;
            if (root.phase === 2) {
                var addBtn = root.find(card, "addProvider");
                if (addBtn) addBtn.clicked();
            } else if (root.phase === 3) {
                var locBtn = root.find(card, "preset-lm-studio");
                var spBtn = root.find(card, "preset-groq-speech");
                root.out.localLabel = locBtn ? String(locBtn.text) : "";
                root.out.hasSpeechPreset = !!spBtn;
                if (locBtn) locBtn.clicked();
            } else if (root.phase === 4) {
                var kLocal = root.find(card, "providerKey");
                root.out.localKeyVisible = kLocal !== null;
                var backBtn = root.find(card, "formBack");
                if (backBtn) backBtn.clicked();
            } else if (root.phase === 5) {
                var oaBtn = root.find(card, "preset-openai");
                if (oaBtn) oaBtn.clicked();
            } else if (root.phase === 6) {
                var nf = root.find(card, "providerName");
                var mf = root.find(card, "providerModel");
                var ef = root.find(card, "providerEndpoint");
                var kf = root.find(card, "providerKey");
                root.out.addPreFill = nf ? (nf.text + "|" + mf.text + "|" + ef.text) : "";
                root.out.addKeyPassword = kf ? (kf.echoMode === TextInput.Password) : false;
                root.out.addKeyEmpty = kf ? (kf.text === "") : false;
                if (nf) nf.text = "My OpenAI";
                if (kf) kf.text = "sk-smoke-secret-key";
                var tBtn = root.find(card, "testProvider");
                if (tBtn) tBtn.clicked();
            } else if (root.phase === 7) {
                var tm = root.find(card, "testMessage");
                root.out.testMsg = tm ? String(tm.text) : "";
                var sBtn = root.find(card, "saveProvider");
                if (sBtn) sBtn.clicked();
            } else if (root.phase === 8) {
                var cn = root.find(card, "customProviderName");
                var cm = root.find(card, "customProviderMeta");
                root.out.savedName = cn ? String(cn.text) : "";
                root.out.savedMeta = cm ? String(cm.text) : "";
                var uBtn = root.find(card, "useProvider");
                if (uBtn) uBtn.clicked();
            } else if (root.phase === 9) {
                root.out.usedChat = overlay.chatProvider;
                root.out.inPicker = overlay.providers.some(function(p) { return p.id === overlay.chatProvider && p.name === "My OpenAI"; });
                var eBtn = root.find(card, "editProvider");
                if (eBtn) eBtn.clicked();
            } else if (root.phase === 10) {
                var ekf = root.find(card, "providerKey");
                var enf = root.find(card, "providerName");
                root.out.editName = enf ? String(enf.text) : "";
                root.out.editKeyPassword = ekf ? (ekf.echoMode === TextInput.Password) : false;
                root.out.editKeyEmpty = ekf ? (ekf.text === "") : false;
                root.out.editKeyPlaceholder = ekf ? String(ekf.placeholderText) : "";
                if (enf) enf.text = "My OpenAI 2";
                var esv = root.find(card, "saveProvider");
                if (esv) esv.clicked();
            } else if (root.phase === 11) {
                var cn2 = root.find(card, "customProviderName");
                root.out.renamed = cn2 ? String(cn2.text) : "";
                var add2 = root.find(card, "addProvider");
                if (add2) add2.clicked();
            } else if (root.phase === 12) {
                var gb = root.find(card, "preset-groq-speech");
                if (gb) gb.clicked();
            } else if (root.phase === 13) {
                var gn = root.find(card, "providerName");
                var gk = root.find(card, "providerKey");
                if (gn) gn.text = "My Groq";
                if (gk) gk.text = "gk-smoke-secret-key";
                var gs = root.find(card, "saveProvider");
                if (gs) gs.clicked();
            } else if (root.phase === 14) {
                root.out.rows = root.findAll(card, "customProviderName", []).map(function(n) { return String(n.text); });
                var uses = root.findAll(card, "useProvider", []);
                root.out.useTexts = uses.map(function(u) { return String(u.text); });
                if (uses.length > 1) uses[1].clicked();
            } else if (root.phase === 15) {
                root.out.metas = root.findAll(card, "customProviderMeta", []).map(function(n) { return String(n.text); });
                var rms = root.findAll(card, "removeProvider", []);
                if (rms.length) rms[0].clicked();
            } else if (root.phase === 16) {
                var okBtn = root.find(card, "confirmOk");
                root.out.confirmShown = !!okBtn;
                if (okBtn) okBtn.clicked();
            } else if (root.phase === 17) {
                root.out.banner = root.find(card, "noticeDismiss") !== null;
                root.out.afterRemoveRows = root.findAll(card, "customProviderName", []).map(function(n) { return String(n.text); });
                root.out.afterRemoveChat = overlay.chatProvider;
                console.log("PRESET " + JSON.stringify(root.out));
                Qt.quit();
            }
        }
    }
}
QML
ln -sf "$work/harness-preset.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-preset"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/preset.log" &
fake=$!
sleep 0.5
timeout 20 quickshell -p "$work/cfg" > "$work/preset.out" 2> "$work/preset.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/preset.err" "$work/preset.out"; then echo "FAIL (preset): QML errors above" >&2; exit 1; fi
if grep -q "sk-smoke-secret-key\|gk-smoke-secret-key" "$work/preset.log" "$work/preset.out" "$work/preset.err"; then echo "FAIL (preset): API key leaked to log or output" >&2; exit 1; fi
python3 - "$work/preset.out" "$work/preset.log" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "PRESET {" in l), None)
if line is None:
    sys.exit("FAIL (preset): no PRESET dump")
d = json.loads(line[line.index("PRESET ") + 7:])
log = open(sys.argv[2]).read().splitlines()
bad = []
if "on this computer" not in d.get("localLabel", ""):
    bad.append(f"local preset not marked 'on this computer': {d.get('localLabel')!r}")
if not d.get("hasSpeechPreset"):
    bad.append("speech preset missing from preset picker")
if d.get("localKeyVisible") is not False:
    bad.append("API key field was visible for local preset")
if d.get("addPreFill") != "OpenAI|gpt-4.1-mini|https://api.openai.com/v1/chat/completions":
    bad.append(f"unexpected preset prefill: {d.get('addPreFill')!r}")
if not d.get("addKeyPassword") or not d.get("addKeyEmpty"):
    bad.append(f"add key field must be password and start empty: {d}")
if d.get("testMsg") != "Connection successful.":
    bad.append(f"test connection did not show 'Connection successful.': {d.get('testMsg')!r}")
if d.get("savedName") != "My OpenAI" or not all(w in d.get("savedMeta", "") for w in ("Chat", "gpt-4.1-mini", "api.openai.com", "key set")):
    bad.append(f"saved custom row mismatch: name={d.get('savedName')!r} meta={d.get('savedMeta')!r}")
if not str(d.get("usedChat", "")).startswith("custom-") or not d.get("inPicker"):
    bad.append(f"Use for chat did not select custom provider: {d}")
if d.get("editName") != "My OpenAI" or not d.get("editKeyPassword") or not d.get("editKeyEmpty") or "leave empty to keep the saved key" not in d.get("editKeyPlaceholder", "").lower():
    bad.append(f"edit form key field check failed: {d}")
if d.get("renamed") != "My OpenAI 2":
    bad.append(f"saved edit did not rename the row: {d.get('renamed')!r}")
if d.get("rows") != ["My OpenAI 2", "My Groq"] or d.get("useTexts") != ["Use for chat", "Use for speech"]:
    bad.append(f"speech provider row missing: {d}")
if len(d.get("metas", [])) != 2 or "in use for chat" not in d["metas"][0] or "in use for speech" not in d["metas"][1] or "Speech" not in d["metas"][1]:
    bad.append(f"in-use marks missing: {d.get('metas')}")
if not d.get("confirmShown") or d.get("rows") is None or d.get("afterRemoveRows") != ["My Groq"] or d.get("afterRemoveChat") != "claude-sub":
    bad.append(f"remove flow failed: {d}")
if not d.get("banner"):
    bad.append("removal notice banner not shown")
for need in ("presets.list", "providers.test", "providers.add", "settings.set chat_provider", "settings.set speech_provider", "providers.update", "providers.remove"):
    if need not in log:
        bad.append(f"daemon log missing {need!r}: {log}")
if bad:
    for b in bad:
        print("FAIL (preset):", b, file=sys.stderr)
    sys.exit(1)
print("preset: add -> test -> save -> use for chat -> edit -> remove ok")
PY

# Nix-fixed chat provider that is a custom one: Use and Remove are off, with the reason
cat > "$work/harness-fixed.qml" <<'QML'
import QtQuick
import Quickshell

ShellRoot {
    id: root
    property int phase: 0
    function find(it, name, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.objectName === name) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = find(kids[i], name, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    Overlay {
        id: overlay
        Component.onCompleted: overlay.open("{}")
    }
    Timer {
        interval: 450; repeat: true; running: true
        onTriggered: {
            root.phase += 1;
            if (root.phase === 3) overlay.showLibrary("providers");   // after the connection: the first load needs it
            if (root.phase < 8) return;
            var card = overlay.geometryRoot();
            var u = root.find(card, "useProvider"), r = root.find(card, "removeProvider"), m = root.find(card, "customProviderMeta");
            console.log("FIXED " + JSON.stringify({ use: u ? u.enabled : null, remove: r ? r.enabled : null, meta: m ? String(m.text) : "" }));
            Qt.quit();
        }
    }
}
QML
ln -sf "$work/harness-fixed.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-fixed"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/fixed.log" --locked-use &
fake=$!
sleep 0.5
timeout 12 quickshell -p "$work/cfg" > "$work/fixed.out" 2> "$work/fixed.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/fixed.err" "$work/fixed.out"; then echo "FAIL (fixed): QML errors above" >&2; exit 1; fi
grep -a 'FIXED {"use":false,"remove":false,"meta":".*set in Nix' "$work/fixed.out" > /dev/null || { echo "FAIL (fixed): Use/Remove not disabled with a reason: $(grep -a FIXED "$work/fixed.out")" >&2; exit 1; }
echo "fixed: a Nix-fixed custom provider cannot be switched or removed"

# export: first-time card ("Not now" turns export_meetings off; "Choose folder…" sets export_folder and exports),
# Settings rows (export_meetings toggle + export_folder row with Change…), and Export now in Library notes view.
cat > "$work/harness-export-notnow.qml" <<'QML'
import QtQuick
import Quickshell

ShellRoot {
    id: root
    property int phase: 0
    property var out: ({})
    function find(it, name, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.objectName === name) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = find(kids[i], name, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    Overlay {
        id: overlay
        Component.onCompleted: overlay.open("{}")
    }
    Timer {
        interval: 450; repeat: true; running: true
        onTriggered: {
            var card = overlay.geometryRoot();
            root.phase += 1;
            if (root.phase === 3) {
                var ec = root.find(card, "exportCard");
                var et = root.find(card, "exportCardTitle");
                var nn = root.find(card, "exportNotNow");
                root.out.cardShown = !!ec;
                root.out.title = et ? String(et.text) : "";
                if (nn) nn.clicked();
            } else if (root.phase === 5) {
                root.out.cardAfter = !!root.find(card, "exportCard");
                overlay.showLibrary("settings");
            } else if (root.phase === 7) {
                var sw = root.find(card, "exportMeetingsToggle");
                root.out.toggleChecked = sw ? sw.checked : null;
                console.log("EXPORT_NOTNOW " + JSON.stringify(root.out));
                Qt.quit();
            }
        }
    }
}
QML
ln -sf "$work/harness-export-notnow.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-export-notnow"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/export-notnow.log" --export-ask &
fake=$!
sleep 0.5
timeout 12 quickshell -p "$work/cfg" > "$work/export-notnow.out" 2> "$work/export-notnow.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/export-notnow.err" "$work/export-notnow.out"; then echo "FAIL (export-notnow): QML errors above" >&2; exit 1; fi
grep -q "settings.set export_meetings" "$work/export-notnow.log" || { echo "FAIL (export-notnow): export_meetings not set" >&2; exit 1; }
grep -a 'EXPORT_NOTNOW {"cardShown":true,"title":"Save meeting notes to a folder?","cardAfter":false,"toggleChecked":false}' "$work/export-notnow.out" > /dev/null || { echo "FAIL (export-notnow): unexpected dump: $(grep -a EXPORT_NOTNOW "$work/export-notnow.out")" >&2; exit 1; }

cat > "$work/harness-export-flow.qml" <<'QML'
import QtQuick
import Quickshell
import qs.Commons

ShellRoot {
    id: root
    property int phase: 0
    property var out: ({})
    function find(it, name, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.objectName === name) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = find(kids[i], name, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function findAll(it, name, acc, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return acc;
        if (it.objectName === name) acc.push(it);
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) findAll(kids[i], name, acc, (depth || 0) + 1);
        return acc;
    }
    function texts(it, depth) {
        if (!it || (depth || 0) > 60) return "";
        var s = typeof it.text === "string" ? it.text : "", kids = it.children || [];
        for (var i = 0; i < kids.length; i++) s += " " + texts(kids[i], (depth || 0) + 1);
        return s;
    }
    // the "⋯" of the meeting row itself: the list is newest first and the fake chat is newer, so the first rowMore is the chat's
    function openMore(card) {
        var m = root.find(root.find(card, "openNotes"), "rowMore");
        if (m) m.clicked();
    }
    Overlay {
        id: overlay
        Component.onCompleted: overlay.open("{}")
    }
    Timer {
        interval: 450; repeat: true; running: true
        onTriggered: {
            var card = overlay.geometryRoot();
            root.phase += 1;
            if (root.phase === 3) {
                root.out.cardShown = !!root.find(card, "exportCard") && !!root.find(card, "exportChoose");
                overlay.chooseExportFolder("/tmp/meetings");
            } else if (root.phase === 5) {
                root.out.cardAfterChoose = !!root.find(card, "exportCard");
                overlay.showLibrary("settings");
            } else if (root.phase === 7) {
                var sw = root.find(card, "exportMeetingsToggle");
                var ff = root.find(card, "exportFolderField");
                var cb = root.find(card, "exportFolderChange");
                root.out.settingsToggle = sw ? sw.checked : null;
                root.out.settingsFolder = ff ? String(ff.text) : "";
                root.out.hasChangeBtn = !!cb;
                if (sw) sw.toggled();
            } else if (root.phase === 9) {
                var sw2 = root.find(card, "exportMeetingsToggle");
                root.out.settingsToggleAfter = sw2 ? sw2.checked : null;
                overlay.exportFolderHook("/tmp/vault");
            } else if (root.phase === 11) {
                var ff2 = root.find(card, "exportFolderField");
                root.out.settingsFolderAfter = ff2 ? String(ff2.text) : "";
                overlay.showLibrary("restore");
            } else if (root.phase === 13) {
                root.openMore(card);
                var eb = root.find(card, "exportNow");
                root.out.hasExportNow = !!eb;
                if (eb) eb.clicked();
                var whens = root.findAll(card, "sessionWhen", []).map(function(w) { return { y: w.mapToItem(null, 0, 0).y, text: String(w.text) }; }).sort(function(a, b) { return a.y - b.y; });
                root.out.whens = whens.map(function(w) { return w.text; });
                root.out.chatWhen = Qt.formatDateTime(new Date(1793400000000), Qt.locale().dateTimeFormat(Locale.ShortFormat));
                var on = root.find(card, "openNotes");
                if (on) on.clicked();
                root.out.notesTitle = root.texts(root.find(card, "notesTitle"));
                root.out.selectedBar = !!root.find(card, "selectedBar");
            } else if (root.phase === 15) {
                var st = root.find(card, "exportStatus");
                root.out.exportStatusOk = st ? String(st.text) : "";
                overlay.exportFolderHook("/tmp/fail");
            } else if (root.phase === 17) {
                root.openMore(card);
                var eb2 = root.find(card, "exportNow");
                if (eb2) eb2.clicked();
            } else if (root.phase === 19) {
                var st2 = root.find(card, "exportStatus");
                root.out.exportStatusErr = st2 ? String(st2.text) : "";
                overlay.library = false;   // the meeting view: the picker needs visible items
            } else if (root.phase === 21) {
                var mo = root.find(card, "meetingOptions");   // the picker sits behind it (#187)
                if (mo) mo.clicked();
                var ml = root.find(card, "meetingLanguage");
                root.out.langPicker = !!ml;
                root.out.langNoNb = ml ? JSON.stringify(ml.options).toLowerCase().indexOf("norw") < 0 && ml.options.length > 1 : false;
                if (ml) ml.changed("pl");
            } else if (root.phase === 23) {
                var mh = root.find(card, "meetingLanguageHint");
                root.out.langHint = mh ? String(mh.text).indexOf("Parakeet detects") >= 0 : false;
                console.log("EXPORT_FLOW " + JSON.stringify(root.out));
                Qt.quit();
            }
        }
    }
}
QML
ln -sf "$work/harness-export-flow.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-export-flow"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/export-flow.log" --export-ask &
fake=$!
sleep 0.5
timeout 20 quickshell -p "$work/cfg" > "$work/export-flow.out" 2> "$work/export-flow.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/export-flow.err" "$work/export-flow.out"; then echo "FAIL (export-flow): QML errors above" >&2; exit 1; fi
python3 - "$work/export-flow.out" "$work/export-flow.log" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "EXPORT_FLOW {" in l), None)
if line is None:
    sys.exit("FAIL (export-flow): no EXPORT_FLOW dump")
d = json.loads(line[line.index("EXPORT_FLOW ") + 12:])
log = open(sys.argv[2]).read().splitlines()
bad = []
if not d.get("cardShown") or d.get("cardAfterChoose") is not False:
    bad.append(f"first-time export card check failed: {d}")
if d.get("settingsToggle") is not True or d.get("settingsToggleAfter") is not False:
    bad.append(f"export_meetings toggle failed: {d}")
if d.get("settingsFolder") != "/tmp/meetings" or not d.get("hasChangeBtn") or d.get("settingsFolderAfter") != "/tmp/vault":
    bad.append(f"export_folder row check failed: {d}")
if not d.get("hasExportNow") or d.get("exportStatusOk") != "Exported to /tmp/vault/2026-10-30 Fake standup":
    bad.append(f"Export now success check failed: {d}")
w = d.get("whens") or []
if len(w) != 2 or not all(w) or w[0] != d.get("chatWhen"):
    bad.append(f"Restore rows must show times, newest (the chat) first: {d}")
if "Fake standup" not in d.get("notesTitle", "") or d.get("selectedBar") is not True:
    bad.append(f"selecting a meeting must show its name above the notes and mark the row: {d}")
if "Could not export the meeting" not in d.get("exportStatusErr", ""):
    bad.append(f"Export now error check failed: {d}")
if not d.get("langPicker") or d.get("langNoNb") is not True or d.get("langHint") is not True:
    bad.append(f"meeting view must show the language picker without Norwegian, and the hint: {d}")
for need in ("settings.set export_folder", "settings.set export_meetings", "meeting.language.set pl", "meetings.export"):
    if need not in log:
        bad.append(f"daemon log missing {need!r}: {log}")
if bad:
    for b in bad:
        print("FAIL (export-flow):", b, file=sys.stderr)
    sys.exit(1)
print("export: first-time card, Settings row, and Export now ok")
PY

# --autoshots: the toggle while recording (confirmation once, a refusal, count, limit) and the Library's Screenshots section.
ln -sf "$here/tests/harness-autoshots.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-autoshots"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/autoshots.log" --live --library &
fake=$!
sleep 0.5
timeout 20 quickshell -p "$work/cfg" > "$work/autoshots.out" 2> "$work/autoshots.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/autoshots.err" "$work/autoshots.out" | grep -av 'GEO {'; then echo "FAIL (autoshots): QML errors above" >&2; exit 1; fi
python3 "$here/tests/check-geometry.py" "$work/autoshots.out"
python3 - "$work/autoshots.out" "$work/autoshots.log" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "AUTOSHOTS {" in l), None)
if line is None:
    sys.exit("FAIL (autoshots): no harness dump")
d = json.loads(line[line.index("AUTOSHOTS ") + 10:])
bad = [f"{k}: want True, got {d.get(k)!r}" for k in ("toggle", "confirm", "noSecondConfirm", "label", "paused", "limit", "rows", "preview", "deleteWording", "deleteConfirm", "afterDelete") if d.get(k) is not True]
if "no meeting window" not in d.get("refusal", ""):
    bad.append(f"the refusal must show as a notice: {d.get('refusal')!r}")
if "reached its limit of 60 automatic screenshots" not in d.get("limitNotice", ""):
    bad.append(f"a click at the limit must show the daemon's limit message: {d.get('limitNotice')!r}")
if "Export folder is read-only." not in d.get("exportError", ""):
    bad.append(f"a delete reply with export_error must show its text: {d.get('exportError')!r}")
log = open(sys.argv[2]).read()
for need in ("autoshots.start", "autoshots.stop", "screenshots.list", "screenshots.get", "screenshots.delete", "test.limit"):
    if need not in log:
        bad.append(f"daemon never received {need!r}")
if bad:
    for b in bad:
        print("FAIL (autoshots):", b, file=sys.stderr)
    sys.exit(1)
print("autoshots: toggle, confirmation, refusal, count, limit, Screenshots section and delete ok")
PY

# Line actions (correct, bookmark, ask), meeting view (timeline, items, bookmarks, regenerate) and saved sources.
ln -sf "$here/tests/harness-lines.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-lines"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/lines.log" --lines &
fake=$!
sleep 0.5
timeout 90 quickshell -p "$work/cfg" > "$work/lines.out" 2> "$work/lines.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/lines.err" "$work/lines.out" | grep -av 'GEO {'; then echo "FAIL (lines): QML errors above" >&2; exit 1; fi
python3 "$here/tests/check-geometry.py" "$work/lines.out"
python3 - "$work/lines.out" "$work/lines.log" <<'PY'
import json, sys
line = next((l for l in open(sys.argv[1], errors="replace") if "LINES {" in l), None)
if line is None:
    sys.exit("FAIL (lines): no harness dump")
d = json.loads(line[line.index("LINES ") + 6:])
bad = []
for key in ("recipeDeleteAsks", "recipesResetAsks", "regenerateHiddenWhenFresh", "shortenedHidesCorrect", "correctedText", "editedMark", "changedAfter", "bookmarkedBefore", "bookmarkReloaded", "quoteShown", "quoteCleared", "staleShown", "regenerateShownWhenStale", "timelineShown", "itemsShown", "minorCollapsed", "minorFocused", "minorShown", "bookmarksShown", "pendingKeepsNotes", "failureKeepsNotes", "retryShown", "regenerated", "chunkJump", "itemJump", "bookmarkJump", "restoredChips", "hasOpenTranscript", "openedTranscript", "interruptedKeepsNotes", "dashAloneKept", "noteCaption", "typedSection", "typedListed", "regenerateAfterTyped", "typedEditOpen", "typedEdited", "typedDeleted", "regenerateHiddenBeforeTyped", "rejectedNoteKept", "pickerListsRecipes", "catchUpWhileRecording", "pickerFilters", "enterRunsRecipe", "arrowsMove", "escapeKeepsText", "shiftEnterUnchanged", "clickRuns", "unmatchedHidesList", "attachmentHidesList", "digitStillPicks", "reconnectRefreshed", "recipesDisabledForOther", "recipesEnabledForCurrent", "currentRunsAndCloses", "otherMeetingMenu", "otherRunsAndCloses", "refusedStaysOpen", "currentAnswerShown", "otherAnswerShown", "recipesListed", "recipeSaved", "recipeEditorFills", "recipeDeleted", "recipesRestored", "cancelStopsWaiting", "editorShowsMarkdown", "cleanCancelNoAsk", "escapeAsks", "dirtyCancelAsks", "declineKeepsDraft", "switchAsks", "editedMarkShown", "regenerateShownWhenEdited", "revertShown", "regenerateAsks", "undoShown", "undoRestored", "retranscribeShown", "retranscribeWarns", "progressShown", "doneShown", "deleteAudioAsks", "audioDeleted", "incompleteNote", "audioChip", "splitShown", "keepAudioOn", "keepOffAsks", "cancelKeepsOn", "confirmTurnsOff", "researchListed", "folderShown", "folderCleared", "otherMeetingKept", "replacedKeepsNow", "splitShowsLastPart", "lateReplyIgnored", "askCancelStopsWaiting", "libraryStatusLatest", "overlayStatusLatest"):
    if d.get(key) is not True:
        bad.append(f"{key}: want True, got {d.get(key)!r}")
for key in ("refusedSettingBack", "settingFocusMoved", "refusedFieldBack", "unchangedFieldKeepsError", "refusedItemBack", "olderFailureApart", "refusalKeepsAnswering", "ownFailureInNow", "reloadShowsEachLineOnce", "reloadKeepsCorrection", "reloadKeepsLiveSpeaker", "jumpKeepsSpeaker", "reloadFindsStoredSpeaker", "resetForgetsSpeaker",
            "unsavedMarked", "unsavedNotInPast", "unsavedBackAfterJump", "otherMeetingSavedIgnored", "savedInPlace", "savedHasActions", "savedDuringRebuild", "savedBetweenPages", "latePlaced", "lateUnsavedReload", "lateStoredReload", "speechAwayShown", "speechAwayGone", "lateKeepsNewer"):   # #216, #223, #233, #235, #242
    if d.get(key) is not True:
        bad.append(f"{key}: want True, got {d.get(key)!r}")
if d.get("replacedRows") != "asked:asked before|answer:answered before|system:new one|system:new two|system:new three":
    bad.append(f"rows after transcribing again: {d.get('replacedRows')!r}")
cmds = open(sys.argv[2]).read()
log_lines = cmds.splitlines()
# Refused changes (#216): each goes out once, and a field left unchanged sends nothing.
for cmd, want in (("settings.set audio_keep_hours", 1), ("settings.set capture_exclude_apps", 0), ("items.update", 1)):
    if log_lines.count(cmd) != want:
        bad.append(f"{cmd!r}: want {want} times, got {log_lines.count(cmd)}")
# Project folder (#180): Clear sends one profiles.folder with an empty path for the selected profile.
folders = [l for l in log_lines if l.startswith("payload profiles.folder ")]
if folders != ['payload profiles.folder {"name": "Backend interview", "path": ""}']:
    bad.append("profiles.folder payloads: " + repr(folders))
# Notes edit (#151): one save to meeting 3; Regenerate sent once, only after confirming, with the flag; Undo.
edits = [l for l in log_lines if l.startswith("payload notes.edit ")]
if len(edits) != 1 or '"meeting": "3"' not in edits[0] or "Owner fix" not in edits[0]:
    bad.append("notes.edit payloads: " + repr(edits))
regen3 = [l for l in log_lines if l.startswith("payload notes.regenerate ") and '"meeting": "3"' in l]
if regen3 != ['payload notes.regenerate {"meeting": "3", "replace_edits": true}']:
    bad.append("notes.regenerate for meeting 3: " + repr(regen3))
if 'payload notes.restore {"meeting": "3", "to": "edit"}' not in log_lines:
    bad.append("no Undo restore for meeting 3")
# The "/" picker (#129): Enter, arrows and a click run recipes; /catch runs catch-up; no match is a question.
if log_lines.count('recipe run {"id": 2}') != 1 or log_lines.count('recipe run {"id": 1}') != 2:
    bad.append("want recipe 2 run once (Enter) and recipe 1 twice (arrows, click)")
# Library (#129): the recorded meeting runs with no restore; another meeting is restored, then run with its id.
runs = [i for i, l in enumerate(log_lines) if l.startswith("recipe run {") and '"meeting"' in l and '"cancel"' not in l]   # the last, cancelled run is checked in the harness
if [log_lines[i] for i in runs] != ['recipe run {"id": 2, "meeting": "1"}', 'recipe run {"id": 1, "meeting": "3"}']:
    bad.append("Library runs: " + repr([log_lines[i] for i in runs]))
elif any(l.startswith("restore id=") for l in log_lines[max(i for i, l in enumerate(log_lines[:runs[0]]) if l.startswith("recipe run")):runs[0]]) or "restore id=3" not in log_lines[runs[0]:runs[1]]:
    bad.append("Library order: no restore before the recorded meeting's run; meeting 3 is restored between the two runs")
if "restore id=refused" not in log_lines:
    bad.append("the refused restore was never attempted")
elif any(l.startswith("recipe run") and '"cancel"' not in l for l in log_lines[log_lines.index("restore id=refused"):]):
    bad.append("a recipe ran after a refused restore")
if 'recipe save {"name": "Risks", "prompt": "List the risks."}' not in log_lines:
    bad.append("daemon never received the recipe save")
for cmd in ('recipe delete {"id": 1}', "recipe reset {}"):   # once: Cancel sends nothing
    if log_lines.count(cmd) != 1:
        bad.append(f"want {cmd!r} once, got {log_lines.count(cmd)}")
for cmd in ("chat.catch_up", "chat.send text=/zzz not a recipe", "typed add text=noted by key"):
    if cmd not in log_lines:
        bad.append(f"daemon never received {cmd!r}")
if sum(l == "recipe list {}" for l in log_lines) < 2:
    bad.append("recipes were not loaded again after the reconnect")
for wrong in ("chat.send text=/stat", "chat.send text=/foll", "chat.send text=/catch", "chat.send text=/"):
    if wrong in log_lines:
        bad.append(f"a picked entry went out as a question: {wrong!r}")
for cmd in ("transcript.edit", "bookmark.set", "bookmarks.list", "notes.get", "items.list", "notes.regenerate", "chat.send line=line-1 text=What does this mean, and what should I say? app_request", "typed add text=ship it", "chat.send line=line-1 text=- with quote", "chat.send text=- with chip", "typed add meeting=", "text=added later", "typed edit id=", "text=edited later", "typed delete id="):
    if cmd not in cmds:
        bad.append(f"daemon never received {cmd!r}")
for wrong in ("typed add text=with quote", "typed add text=with chip", "chat.send text=- ship it", "chat.send text=ship it"):
    if wrong in cmds:
        bad.append(f"daemon got {wrong!r}")
if "chat.send text=- with chip\n\nchip body" not in cmds:
    bad.append("the chip's text did not go with the '-' line")
log_lines = cmds.splitlines()
if sum(l.startswith("typed add ") and "x" * 501 not in l and "noted by key" not in l for l in log_lines) != 2 or "chat.send text=-" in log_lines:
    bad.append("a bare '-' must send nothing; want exactly the two typed adds")
for cmd in ():
    if cmd not in cmds:
        bad.append(f"daemon never received {cmd!r}")
sends = [l for l in cmds.splitlines() if l.startswith("chat.send")]
if [l.endswith(" app_request") for l in sends if "text=typed q" in l] != [False]:
    bad.append(f"typed text must not send app_request: {sends}")
if [l for l in sends if l == "chat.send text=What should I say? app_request"] != ["chat.send text=What should I say? app_request"] * 2:
    bad.append(f"the button and its retry must both send app_request: {sends}")
if bad:
    for b in bad:
        print("FAIL (lines):", b, file=sys.stderr)
    sys.exit(1)
print("lines: correct, bookmark, ask, meeting view links, regenerate and saved sources ok")
PY
# Both deletion entry points share preview and confirmation.
ln -sf "$here/tests/harness-delete-export.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-delete-export"
mkdir -m 700 "$XDG_RUNTIME_DIR"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/delete-export.log" --interviewer --delete-export &
fake=$!
sleep 0.5
timeout 15 quickshell -p "$work/cfg" > "$work/delete-export.out" 2> "$work/delete-export.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/delete-export.err" "$work/delete-export.out"; then exit 1; fi
python3 - "$work/delete-export.out" <<'CHECK'
import json, sys
line = next((line for line in open(sys.argv[1]) if "DELETE_EXPORT " in line), "")
observed = json.loads(line.split("DELETE_EXPORT ", 1)[1]) if line else {}
expected = {"meetingChoice": True, "meetingKept": True, "candidateKeptEdit": True, "refusedNoteBack": True}
if observed != expected:
    sys.exit(f"FAIL (delete export): {observed}")
print("delete export: database-only default and candidate cleanup outcome passed")
CHECK
# Discard offer: the notification, the daemon-guarded command and the Library's notes header.
ln -sf "$here/tests/harness-discard.qml" "$work/cfg/shell.qml"
export XDG_RUNTIME_DIR="$work/run-discard"
mkdir -m 700 "$XDG_RUNTIME_DIR"
: > "$work/notify.log"; rm -f "$work/discard.count"
# the stub answers the discard offers in order: Discard (10), Discard (99), Discard (98), then Keep (97)
printf '#!/bin/sh\necho "$@" >> "%s/notify.log"\ncase "$*" in *-A\ discard=*) ;; *) exit 0;; esac\necho x >> "%s/discard.count"\ncase $(wc -l < "%s/discard.count") in 1|2|3) echo discard;; *) echo no;; esac\n' "$work" "$work" "$work" > "$work/bin/notify-send"
python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/discard.log" --discard &
fake=$!
sleep 0.5
timeout 20 quickshell -p "$work/cfg" > "$work/discard.out" 2> "$work/discard.err" || true
kill "$fake" 2>/dev/null || true
if grep -aE "$qml_bad" "$work/discard.err" "$work/discard.out"; then exit 1; fi
python3 - "$work/discard.out" "$work/discard.log" "$work/notify.log" <<'CHECK'
import json, sys
line = next((l for l in open(sys.argv[1]) if "DISCARD " in l), "")
d = json.loads(line.split("DISCARD ", 1)[1]) if line else {}
log, notify = open(sys.argv[2]).read(), open(sys.argv[3]).read()
bad = []
if d.get("summons") != ['{"meeting":"99"}']:
    bad.append(f"summons: {d.get('summons')!r}")
for key in ("openedAbsent", "noDiscardWhenFalse", "discardWhenTrue", "confirmOpened"):
    if d.get(key) is not True:
        bad.append(f"{key}: want True, got {d.get(key)!r}")
offers = [l for l in notify.splitlines() if "-A discard=Discard" in l]
if len(offers) != 4 or any("-A no=Keep" not in l for l in offers):
    bad.append(f"offers need discard=Discard and no=Keep: {offers}")
if "Short test call looks like it wasn't a meeting." not in offers[0] or any("This session looks like it wasn't a meeting." not in l for l in offers[1:]):
    bad.append(f"offer titles: {offers}")
if "payload session.discard id=10" not in log or "payload session.discard id=99" not in log or "payload session.discard id=98" not in log:
    bad.append("the three Discard answers must each send session.discard")
if "payload session.discard id=97" in log:
    bad.append("Keep must send nothing")
if "session.delete.preview" not in log:
    bad.append("needs_confirmation from the Library must reach the delete preview")
if any(l.strip() == "session.delete" for l in log.splitlines()):
    bad.append("a discard must never send session.delete")
if "payload session.discard id=3 exports=keep token=" not in log:
    bad.append("confirming the export dialog must send session.discard with exports=keep")
if "payload notes.get meeting=99" not in log:
    bad.append("the summon must open meeting 99's notes")
if bad:
    for b in bad:
        print("FAIL (discard):", b, file=sys.stderr)
    sys.exit(1)
print("discard: offer, Keep, daemon refusal, confirmation path and notes header passed")
CHECK
echo "smoke ok"
