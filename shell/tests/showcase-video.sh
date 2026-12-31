#!/usr/bin/env bash
# Films docs/video/showcase.mp4 and its poster: the real plugin on a stock Nixarchy desktop, in a VM made for this run
# and removed afterwards, with the invented meeting of fake-daemon.py. The VM shares no folder and gets no login or agent.
# Needs `nixarchy vm`, KVM and ffmpeg. usage: [VM_NAME=name] showcase-video.sh [OUT_DIR]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
out=$(realpath -m "${1:-$repo/docs/video}")
vm=${VM_NAME:-meetingai-video-$$}
calc() { awk "BEGIN { printf \"%.3f\", $1 }"; }
pkg() { nix build --no-link --print-out-paths --inputs-from "$repo" "nixpkgs#$1" | head -1; }
plugin=$(nix build --no-link --print-out-paths "$repo#plugin")
recorder=$(pkg wf-recorder)/bin/wf-recorder
fonts=$(pkg nerd-fonts.jetbrains-mono)
font=$(find "$fonts" -name 'JetBrainsMonoNerdFont-Regular.ttf' | head -1)
bold=$(find "$fonts" -name 'JetBrainsMonoNerdFont-Bold.ttf' | head -1)
[ -f "$font" ] && [ -f "$bold" ] || { echo "FAIL: no font" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
nixarchy vm create "$vm" --template nixarchy-desktop   # refuses a name that is taken, before the VM's clean-up is set
cleanup() {
    local rc=$?
    cd /   # not in the folder that goes away
    rm -rf "$work"
    nixarchy vm stop "$vm" >/dev/null 2>&1 || true   # not running: nothing to stop
    nixarchy vm rm "$vm" || { echo "FAIL: VM $vm is still there" >&2; rc=1; }
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
nixarchy vm run --detach --no-ssh-agent --no-gpg-agent "$vm"
nixarchy vm wait-ready "$vm" --timeout 120
share=$(nixarchy vm list --json | jq -er --arg vm "$vm" '.[] | select(.name == $vm) | .dir')/share

cp -rL "$plugin" "$share/plugin"
chmod -R u+w "$share/plugin"
cp "$here/fake-daemon.py" "$here/showcase-video-guest.sh" "$share/"
echo "$recorder" >"$share/recorder"
cat >"$share/release-notes.md" <<'MD'
# Release notes (draft)

## New
- Offline mode: read and edit without a connection.
- Changes are sent when you are back online.

## Fixed
- The app starts faster on older phones.

## Rollout
- 10% of users first, then everyone.
MD
echo "Copied into the VM:"; (cd "$share" && find . -type f | sort)
timeout 300 nixarchy vm exec "$vm" -- bash -l /mnt/host/showcase-video-guest.sh
cp "$share/marks" "$work/"
# wf-recorder labels its normal-range video as full range, which washes the colours out.
ffmpeg -loglevel error -i "$share/raw.mp4" -c copy -bsf:v h264_metadata=video_full_range_flag=0 "$work/raw.mp4"

# The captions sit in a band under the app's card. Text goes through files, so nothing in it needs escaping;
# neither does the path, because ffmpeg runs inside the folder.
cd "$work"
declare -A at
while read -r name t; do at[$name]=$t; done <"$work/marks"
bg=0x1a1b26 fg=0xc0caf5 blue=0x7aa2f7 dim=0x9aa5ce
filter="drawbox=y=1018:w=iw:h=62:color=$bg@1:t=fill"
text() { printf '%s' "$2" >"$work/$1.txt"; }
text note "Invented meeting, replayed by a test program"
filter+=",drawtext=fontfile=$font:textfile=note.txt:fontsize=22:fontcolor=$dim:x=w-tw-40:y=1038"
caption() {   # scene, next scene, text
    text "$1" "$3"
    filter+=",drawtext=fontfile=$bold:textfile=$1.txt:fontsize=32:fontcolor=$fg:x=40:y=1032:enable='between(t,${at[$1]},${at[$2]})'"
}
caption live items "Follow the call as a live transcript"
caption items ask "Actions, decisions and questions, collected as you talk"
caption ask compact "Ask while the call goes on"
caption compact library "A small card when you need the screen"
caption library end "Notes you can search later"
card() {   # name, big line, small line, seconds
    text "$1-a" "$2"; text "$1-b" "$3"
    ffmpeg -loglevel error -y -f lavfi -i "color=$bg:s=1920x1080:r=30:d=$4" -vf "drawtext=fontfile=$bold:textfile=$1-a.txt:fontsize=72:fontcolor=$blue:x=(w-tw)/2:y=440,drawtext=fontfile=$font:textfile=$1-b.txt:fontsize=36:fontcolor=$fg:x=(w-tw)/2:y=560,format=yuv420p" -c:v libx264 -crf 16 "$work/$1.mp4"
}
card title "nixarchy-meetingai" "A meeting copilot for Omarchy on NixOS" 4
card last "nixarchy-meetingai" "github.com/olafkfreund/nixarchy-meetingai" 4
start=$(calc "${at[live]} - 0.7")
len=$(calc "${at[end]} - $start")
ffmpeg -loglevel error -y -i "$work/title.mp4" -i "$work/raw.mp4" -i "$work/last.mp4" -filter_complex "
    [1]$filter,trim=$start:${at[end]},setpts=PTS-STARTPTS,fps=30,format=yuv420p,settb=AVTB[app];
    [0]settb=AVTB[a];[2]settb=AVTB[c];
    [a][app]xfade=duration=0.5:offset=3.5[ab];
    [ab][c]xfade=duration=0.5:offset=$(calc "3.5 + $len - 0.5")[v]" \
    -map '[v]' -an -c:v libx264 -preset slow -crf 23 -pix_fmt yuv420p -color_range tv -movflags +faststart "$work/showcase.mp4"
ffmpeg -loglevel error -y -ss "$(calc "${at[compact]} - $start + 2")" -i "$work/showcase.mp4" -frames:v 1 -vf scale=1280:-1 "$work/poster.png"

size=$(stat -c %s "$work/showcase.mp4")
[ "$size" -le 10000000 ] || { echo "FAIL: $size bytes, GitHub takes 10 MB" >&2; exit 1; }
[ "$(ffprobe -v error -show_entries stream=codec_name -of csv=p=0 "$work/showcase.mp4")" = h264 ] || { echo "FAIL: not one silent H.264 stream" >&2; exit 1; }
mkdir -p "$out"
cp "$work/showcase.mp4" "$work/poster.png" "$out/"
ls -l "$out"
