#!/usr/bin/env bash
# Runs inside the VM of showcase-video.sh: turns the plugin on, plays the invented meeting and films the screen.
# Leaves raw.mp4 and marks (scene name, seconds into the film) in the shared folder.
set -euo pipefail
in=/mnt/host
export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
# The VM is ready before its desktop is, and the desktop's first run restarts the shell and resets the screen.
for _ in $(seq 120); do [ -e ~/.local/state/omarchy/done/first-run-user ] && break; sleep 1; done
[ -e ~/.local/state/omarchy/done/first-run-user ] || { echo "FAIL: the desktop did not finish its first run" >&2; exit 1; }
HYPRLAND_INSTANCE_SIGNATURE=$(find "$XDG_RUNTIME_DIR/hypr" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' | head -1)
export HYPRLAND_INSTANCE_SIGNATURE
recorder=$(cat "$in/recorder")
sock=$XDG_RUNTIME_DIR/nixarchy-meetingai/daemon.sock
overlay() { omarchy-shell shell summon nixarchy.meetingai "$1"; }

mkdir -p ~/.config/omarchy/plugins "$(dirname "$sock")"
cp -r "$in/plugin" ~/.config/omarchy/plugins/nixarchy.meetingai
omarchy-shell shell rescanPlugins
enabled=
for _ in $(seq 20); do omarchy plugin enable nixarchy.meetingai --section right && enabled=1 && break; sleep 1; done
[ -n "$enabled" ] || { echo "FAIL: the plugin was not turned on" >&2; exit 1; }
# In the config, so that a reload keeps it.
cat >>~/.config/hypr/monitors.lua <<'LUA'
omarchy_monitor_panel_settings = false
hl.monitor({ output = "Virtual-1", mode = "1920x1080@60", position = "0x0", scale = 1.25 })
LUA
hyprctl reload
omarchy-shell notifications setDnd on
omarchy-toggle-idle stay-awake   # nobody touches the VM, and it would lock its screen
foot --font=monospace:size=13 -- sh -c "tput civis; cat $in/release-notes.md; sleep infinity" >/dev/null 2>&1 &   # invented work to come back to
sleep 20   # turning the plugin on restarts the shell
pointer() { hyprctl eval "hl.dispatch(hl.dsp.cursor.move({ x = $1, y = $2 }))"; }
pointer 1535 863   # out of the picture

"$recorder" -r 30 -c libx264 -p preset=ultrafast -p crf=14 -f "$in/raw.mp4" >"$in/recorder.log" 2>&1 &
rec=$!
: >/tmp/marks
mark() { echo "$1 $(date +%s%3N)" >>/tmp/marks; }

sleep 1
python3 "$in/fake-daemon.py" "$sock" /tmp/fake.log --showcase-video >/tmp/fake.out 2>&1 &
for _ in $(seq 50); do [ -S "$sock" ] && break; sleep 0.1; done
[ -S "$sock" ] || { cat /tmp/fake.out >&2; echo "FAIL: the replay program did not start" >&2; exit 1; }
mark live; overlay '{}'
sleep 13
mark items; sleep 7
mark ask; pointer 1000 768; sleep 1   # on the question field: the overlay takes the keyboard only under the pointer
wtype -d 70 "What should I say?"; sleep 0.6; wtype -k Return; sleep 12
pointer 1535 863; omarchy-shell meetingai compact; sleep 0.6; mark compact; sleep 7
omarchy-shell shell hide nixarchy.meetingai; sleep 0.4   # card to library in one step stretches the window for a moment
omarchy-shell meetingai meetings; sleep 0.6; mark library; sleep 4
overlay '{"meeting":"1"}'; sleep 7
mark end
kill -INT "$rec" || { tail -c 600 "$in/recorder.log" >&2; exit 1; }
timeout 20 tail --pid="$rec" -f /dev/null   # it has written the file
# The film ends at the last mark (the level meters move all the time), so its length says when it began.
awk -v len="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$in/raw.mp4")" \
    '{ n[NR] = $1; t[NR] = $2 } END { for (i = 1; i <= NR; i++) printf "%s %.3f\n", n[i], len - (t[NR] - t[i]) / 1000 }' /tmp/marks >"$in/marks"
