#!/usr/bin/env bash
# nixarchy-meetingai-menu against fakes of the daemon CLI, the Omarchy picker, omarchy-shell and notify-send (#139).
# usage: menu.sh [SCRIPT]   (default: packaging/nixarchy-meetingai-menu from the repo root)
set -euo pipefail
here=$(cd "$(dirname "$0")/../.." && pwd)
script=$(realpath "${1:-$here/packaging/nixarchy-meetingai-menu}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export TZ=Europe/Oslo TZDIR=${TZDIR:-/etc/zoneinfo}   # without TZDIR, glibc and jq fall back to UTC
mkdir "$work/bin"

cat >"$work/bin/nixarchy-meetingai" <<'EOF'
#!/usr/bin/env bash
[ $# = 3 ] && [ "$1" = ctl ] && [ "$2" = --agent ] && [ "$3" = session.list ] || exit 64
case $MENU_CASE in
    down) exit 1 ;;
    chats) echo '{"id":1,"ok":true,"data":[{"id":"c1","kind":"chat","title":"A chat","updated_at":1796387081954}]}' ;;
    baddate) echo '{"id":1,"ok":true,"data":[{"id":"m-bad","kind":"meeting","title":"Odd","started_at":"bad"},{"id":"m-ok","kind":"meeting","title":"Fine","started_at":"2026-12-01 09:00:00"}]}' ;;
    tab) printf '%s\n' '{"id":1,"ok":true,"data":[{"id":"m-tab","kind":"meeting","title":"Plan\tning","started_at":"2026-12-03 09:00:00","duration_seconds":60,"line_count":3,"capture_interrupted":false}]}' ;;
    *) cat <<'J'
{"id":1,"ok":true,"data":[
 {"id":"c1","kind":"chat","title":"A chat","updated_at":1796387081954},
 {"id":"m-new","kind":"meeting","title":"Standup","started_at":"2026-12-03 09:00:00","duration_seconds":900,"line_count":40,"capture_interrupted":false},
 {"id":"m-old","kind":"meeting","title":"Standup","started_at":"2026-12-01 09:00:00","duration_seconds":800,"line_count":30,"capture_interrupted":false}]}
J
    ;;
esac
EOF
cat >"$work/bin/omarchy-menu-select" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" >"$MENU_LOG.select"
[ -n "${MENU_PICK:-}" ] && printf '%s\n' "$MENU_PICK"
exit "${MENU_RC:-0}"
EOF
for f in omarchy-shell:shell notify-send:notify; do
    # shellcheck disable=SC2016 # expanded by the fake when it runs
    printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$*" >>"$MENU_LOG.%s"\n' "${f#*:}" >"$work/bin/${f%%:*}"
done
sed -i "1s|.*|#!$(command -v bash)|" "$work/bin/"*   # no /usr/bin/env in the Nix build sandbox
chmod +x "$work/bin/"*

fails=0
rc=0
run() {   # run CASE PICK RC: sets $rc; the fakes log to $MENU_LOG.*
    n=$((${n:-0} + 1)); export MENU_LOG="$work/$n" MENU_CASE=$1 MENU_PICK=$2 MENU_RC=$3
    PATH="$work/bin:$PATH" bash "$script" && rc=0 || rc=$?
}
fail() { echo "FAIL $1"; fails=$((fails + 1)); }
log() { cat "$MENU_LOG.$1" 2>/dev/null || true; }
nl=$'\n' tab=$'\t'

# 1: two same-named meetings, newest first, local dates, no chat; picking the second opens its id
run two "Standup${tab}Tue 1 Dec 10:00 · m-old" 0
[ "$(tail -n +2 "$MENU_LOG.select")" = "󰍩${tab}Standup${tab}Thu 3 Dec 10:00 · m-new${nl}󰍩${tab}Standup${tab}Tue 1 Dec 10:00 · m-old" ] || fail "rows: $(log select)"
[ "$(log shell)" = 'shell summon nixarchy.meetingai {"meeting":"m-old"}' ] && [ "$rc" = 0 ] || fail "summon second: $(log shell)"
# 2: a tab in a title becomes a space
run tab "" 1
grep -qF "${tab}Plan ning${tab}" "$MENU_LOG.select" || fail "tab in title"
# 3: cancel
run two "" 1
[ "$rc" = 0 ] && [ -z "$(log shell)" ] || fail "cancel"
# 4: picker failure
run two "" 2
[ "$rc" = 1 ] && [ -z "$(log shell)" ] && [ "$(log notify | wc -l)" = 1 ] || fail "picker failure"
# 5: daemon down
run down "" 0
[ "$rc" = 0 ] && grep -q "not running" "$MENU_LOG.notify" && [ ! -e "$MENU_LOG.select" ] || fail "daemon down"
# 6: only chats
run chats "" 0
[ "$rc" = 0 ] && grep -q "No meetings yet" "$MENU_LOG.notify" && [ ! -e "$MENU_LOG.select" ] || fail "no meetings"
# 7: a pick whose id is not an id
run two 'x · ;rm' 0
[ "$rc" = 1 ] && [ -z "$(log shell)" ] || fail "bad id"

# 8: a well-formed id the menu never offered
run two "Standup${tab}Tue 1 Dec 10:00 · not-listed" 0
[ "$rc" = 1 ] && [ -z "$(log shell)" ] || fail "unlisted id"
# 9: an unparsable date keeps its row (raw text) and the rows after it
run baddate "" 1
[ "$(tail -n +2 "$MENU_LOG.select")" = "󰍩${tab}Odd${tab}bad · m-bad${nl}󰍩${tab}Fine${tab}Tue 1 Dec 10:00 · m-ok" ] || fail "bad date: $(log select)"

if [ "$fails" != 0 ]; then echo "menu: $fails failed"; exit 1; fi
echo "menu: 9 cases ok"
