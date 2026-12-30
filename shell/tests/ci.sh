#!/usr/bin/env bash
# The shell suite, headless: what the `shell` flake check and the CI fallback run.
# Not here: smoke-real.sh, which needs the app (the `shell-real` flake check).
# usage: ci.sh [OUT_DIR]   (crops land in OUT_DIR/<scenario>-<scale>). Needs the tools and
# variables of `nix develop .#shell`; the scripts it calls must never get MEETINGAI_ON_DESKTOP.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-${TMPDIR:-/tmp}/meetingai-ci}
unset MEETINGAI_ON_DESKTOP
[ -w "${HOME:-/nonexistent}" ] || export HOME=$(mktemp -d)
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-$(mktemp -d)}   # live-shots reads it before it makes its own
chmod 700 "$XDG_RUNTIME_DIR"
export MEETINGAI_GEOMETRY=1

step() { echo "=== $*"; }
step lint;       bash "$here/lint.sh"
step smoke;      bash "$here/smoke.sh"
step call-state; bash "$here/call-state.sh"
step states;     bash "$here/states.sh"
step log;        bash "$here/log.sh"
step settings;   bash "$here/settings.sh"
step keys;       bash "$here/keys.sh"
for scale in 100 150; do
    for scenario in live compact k8s team team-answer team-minor interviewer r5 first-run no-daemon error providers stopping inactivity window-states voice-command watch-alert speakers show-prompt fallback-toast; do
        step "live-shots $scenario $scale%"
        SCENARIO=$scenario SCALE=$scale bash "$here/live-shots.sh" "$out/$scenario-$scale"
    done
done
step "live-shots compact at a small stored size, 140%"
SCENARIO=compact SCALE=140 COMPACT_SIZE=603x178 bash "$here/live-shots.sh" "$out/compact-small-140"   # #187: showed no answer text
step contrast
t=$(dirname "${OMARCHY_SHELL_TREE:-/nix/store/gmshfnfmc8wrz4f85f49b3xx1j8a6v0l-nixarchy-omarchy-tree/shell}")/themes
python3 "$here/contrast.py" "$t/flexoki-light/colors.toml" "$t/catppuccin-latte/colors.toml" "$t/white/colors.toml"
echo "shell suite ok"
