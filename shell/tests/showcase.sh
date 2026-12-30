#!/usr/bin/env bash
# Makes the README pictures and the demo clip from an invented meeting (fake-daemon.py --showcase).
# Always on the private headless screen, with its own runtime folder and home: never the owner's desktop,
# daemon or settings. Needs the shellTestEnv variables of flake.nix, plus grim, wf-recorder and ffmpeg.
# usage: [THEME=tokyo-night] showcase.sh [OUT_DIR]
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$here/../docs/images}
tree=${OMARCHY_SHELL_TREE:?set it as in shellTestEnv of flake.nix}
theme=$(dirname "$tree")/themes/${THEME:-tokyo-night}
[ -d "$theme" ] || { echo "FAIL: no theme $theme" >&2; exit 1; }
unset MEETINGAI_ON_DESKTOP
work=$(mktemp -d /tmp/nm.XXXX)   # short: unix socket paths cap at 108 bytes
trap 'kill $(jobs -p) 2>/dev/null || true; chmod -R u+w "$work"; rm -rf "$work"' EXIT
. "$here/tests/headless.sh"
[ "$HEADLESS" = 1 ] || { echo "FAIL: not on the headless screen" >&2; exit 1; }

mkdir -p "$out" "$work/shots" "$work/cfg" "$work/home/.local/state/omarchy/current"
ln -s "$theme" "$work/home/.local/state/omarchy/current/theme"
cp -rs "$tree"/* "$work/cfg/"
rm -f "$work/cfg/shell.qml"
for f in "$here"/*.qml; do ln -s "$f" "$work/cfg/$(basename "$f")"; done
ln -s "$here/tests/harness-showcase.qml" "$work/cfg/shell.qml"
export HOME="$work/home" XDG_RUNTIME_DIR="$work/run"
unset XDG_CONFIG_HOME XDG_STATE_HOME XDG_DATA_HOME XDG_CACHE_HOME
mkdir -m 700 "$XDG_RUNTIME_DIR"

python3 "$here/tests/fake-daemon.py" "$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock" "$work/fake.log" --showcase &
sleep 0.5
timeout 60 quickshell -p "$work/cfg" > "$work/qs.out" 2>&1 &
qs=$!
card="510,160 900x760"   # Overlay.qml's default card, centred on 1920x1080
ready() {   # wait until the harness says this state is on the screen
    for _ in $(seq 400); do
        grep -aq "SHOT $1" "$work/qs.out" && return
        kill -0 "$qs" 2>/dev/null || break
        sleep 0.1
    done
    cat "$work/qs.out" >&2; echo "FAIL: '$1' never showed" >&2; exit 1
}
ready start
wf-recorder -g "$card" -c libx264 -r 15 -f "$work/demo.mp4" > "$work/rec.log" 2>&1 &
rec=$!
ready items; grim -g "$card" "$work/shots/items.png"
ready live-answer
sleep 1; kill -INT "$rec"; wait "$rec" || true
ready notes; grim -g "$card" "$work/shots/notes.png"
ready settings; grim -g "$card" "$work/shots/settings.png"
ready compact; grim -g "1460,40 420x212" "$work/shots/compact.png"
wait "$qs" || true
if grep -aE 'ERROR|\.qml:[0-9]+|Binding loop|TypeError|ReferenceError' "$work/qs.out"; then echo "FAIL: QML errors above" >&2; exit 1; fi
ffmpeg -loglevel error -y -i "$work/demo.mp4" -vf "fps=8,scale=720:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=160[p];[b][p]paletteuse=dither=none" "$work/shots/demo.gif"
cp "$work"/shots/* "$out/"   # only a run without errors replaces the pictures
ls -l "$out"
