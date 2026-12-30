#!/usr/bin/env bash
# qmllint with the omarchy tree (as qs.Commons / qs.Ui) and quickshell on the
# import path. Expects qmllint, QT_QML dir and the quickshell qml dir; override
# with OMARCHY_SHELL_TREE, QMLLINT, QUICKSHELL_QML, QT_QML.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
tree=${OMARCHY_SHELL_TREE:-/nix/store/gmshfnfmc8wrz4f85f49b3xx1j8a6v0l-nixarchy-omarchy-tree/shell}
qt=${QT_QML:-/nix/store/0jnxd2cwya279hyr7hmklbpdb0298lg1-qtdeclarative-6.12.0}
qs=${QUICKSHELL_QML:-/nix/store/cdgy4lw5j55scph4r8vqfgix46lisfbr-quickshell-0.3.2/lib/qt-6/qml}
w=$(mktemp -d); trap 'rm -rf "$w"' EXIT
mkdir "$w/qs"; ln -s "$tree/Commons" "$w/qs/Commons"; ln -s "$tree/Ui" "$w/qs/Ui"
lint() { "${QMLLINT:-$qt/bin/qmllint}" -I "$w" -I "$qs" -I "$qt/lib/qt-6/qml" "$@"; }
# #216: the gate must refuse a file that has a warning, or it gates nothing.
echo 'import QtQuick; Item { width: notDefinedAnywhere }' > "$w/Wrong.qml"
if lint --max-warnings 0 "$w/Wrong.qml" >/dev/null 2>&1; then echo "FAIL (lint): a file with a warning passed" >&2; exit 1; fi
# A singleton draws one warning without a line number (spec S8: it would need a qmldir in shell/,
# which we do not have), so each such file goes alone and may have that one.
plain=() singletons=()
for f in "$here"/*.qml; do
    if [ "$(head -n1 "$f")" = "pragma Singleton" ]; then singletons+=("$f"); else plain+=("$f"); fi
done
# Some warnings (a `var` in a block) count but are not printed as text, so a refusal prints them as JSON.
lint --max-warnings 0 "${plain[@]}" || { lint --json - "${plain[@]}"; exit 1; }
for f in "${singletons[@]}"; do lint --max-warnings 1 "$f"; done
# #197: a view that draws Markdown takes its text through safeMarkdown, so model text cannot load images.
python3 - "$here" <<'PY'
import glob, sys
bad = []
for path in sorted(glob.glob(sys.argv[1] + "/*.qml")):
    text = open(path).read()
    at = text.find("Text.MarkdownText")
    while at >= 0:
        start, depth = at, 0
        while depth >= 0:   # back to the brace that opens this element
            start -= 1
            depth += {"}": 1, "{": -1}.get(text[start], 0)
        end, depth = start + 1, 1
        while depth:
            depth += {"{": 1, "}": -1}.get(text[end], 0)
            end += 1
        if "safeMarkdown(" not in text[start:end]:
            bad.append(f"{path.rsplit('/', 1)[-1]}:{text.count(chr(10), 0, at) + 1}")
        at = text.find("Text.MarkdownText", at + 1)
# #216: only Client.qml opens addresses, so a link in model text always goes through openAnswerLink.
opens = [name for path in sorted(glob.glob(sys.argv[1] + "/*.qml"))
         if (name := path.rsplit("/", 1)[-1]) != "Client.qml" and "openUrlExternally" in open(path).read()]
if opens:
    sys.exit(f"FAIL (lint): openUrlExternally outside Client.qml: {', '.join(opens)}")
if bad:
    sys.exit(f"FAIL (lint): Markdown without safeMarkdown: {', '.join(bad)}")
PY
python3 "$(dirname "$0")/settings.py"   # every setting of the daemon has a place in the Settings tab (#255)
python3 "$(dirname "$0")/buttons.py"   # a word without a border does not look like a button (#253)
