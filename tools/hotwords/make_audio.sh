#!/usr/bin/env bash
# Builds the synthetic test set for the hotwords measurement (#136).
# Usage: tools/hotwords/make_audio.sh OUT_DIR
# Writes OUT_DIR/<voice>-<n>.wav (16 kHz mono) and OUT_DIR/<voice>-<n>.txt (the reference text).
# The names and sentences are invented. Voice models are downloaded into OUT_DIR/voices; nothing
# generated belongs in the repository.
set -euo pipefail
out=${1:?usage: make_audio.sh OUT_DIR}
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out/voices"
voices=(
    "en/en_US/lessac/medium/en_US-lessac-medium"
    "en/en_GB/alan/medium/en_GB-alan-medium"
)
base=https://huggingface.co/rhasspy/piper-voices/resolve/main
for v in "${voices[@]}"; do
    name=$(basename "$v")
    for ext in onnx onnx.json; do
        [ -s "$out/voices/$name.$ext" ] || curl -fsSL -o "$out/voices/$name.$ext" "$base/$v.$ext"
    done
done
# 40 sentences: each template twice, people rotated so every name is spoken; products are
# the single-word lines of names.txt.
python3 -I - "$here/names.txt" "$here/sentences.txt" "$out/sentences.txt" <<'PY'
import sys
names = [l.strip() for l in open(sys.argv[1]) if l.strip()]
people = [n for n in names if " " in n]
templates = [l.rstrip("\n") for l in open(sys.argv[2]) if l.strip()]
lines, k = [], 0
for round_ in range(2):
    for t in templates:
        a, b = people[k % len(people)], people[(k + 7) % len(people)]
        k += 1
        lines.append(t.replace("{a}", a).replace("{b}", b))
open(sys.argv[3], "w").write("\n".join(lines) + "\n")
PY
n=0
while IFS= read -r line; do
    n=$((n + 1))
    for v in "${voices[@]}"; do
        name=$(basename "$v")
        id="$name-$(printf %02d "$n")"
        printf '%s\n' "$line" > "$out/$id.txt"
        printf '%s\n' "$line" | piper --model "$out/voices/$name.onnx" --output_file "$out/$id.raw.wav" 2>/dev/null
        sox "$out/$id.raw.wav" -r 16000 -c 1 -b 16 "$out/$id.wav"
        rm -f "$out/$id.raw.wav"
    done
done < "$out/sentences.txt"
echo "$(find "$out" -maxdepth 1 -name '*.wav' | wc -l) files in $out"
