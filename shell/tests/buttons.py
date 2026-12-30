#!/usr/bin/env python3
"""Fails on a button with only a word on it and no border: it looks like plain text (#253).

Skipped: buttons with an icon, choices of one out of several (`active`), list entries (`elidable`), and ALLOWED below.
usage: buttons.py [folder with the .qml files]
"""
import glob, os, re, sys

# file: objectName or label of the buttons that stay plain, and why
ALLOWED = {
    "Header.qml": {"speechAway", "audioKept"},  # signs beside the recording time
    "Library.qml": {"restore", "rowMore",  # on every meeting row; #255 removes "Restore" there
                    "minorToggle"},  # opens a list
    "Composer.qml": {"\\u00d7"},  # the x on a chip
    "Transcript.qml": {"\\u22ef"},  # the three dots at the end of a line
}


def blocks(text):
    for m in re.finditer(r"\bIconButton \{", text):
        depth, i = 0, m.end() - 1
        while True:
            depth += {"{": 1, "}": -1}.get(text[i], 0)
            i += 1
            if depth == 0:
                break
        yield text.count("\n", 0, m.start()) + 1, text[m.end():i]


bad, seen = [], 0
folder = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
for path in sorted(glob.glob(os.path.join(folder, "*.qml"))):
    name = os.path.basename(path)
    for line, body in blocks(open(path, encoding="utf-8").read()):
        seen += 1
        label = re.search(r'(?:^|[\s;])text: (.+?)(?=;|\n|$)', body)
        if not label or re.search(r"\b(iconText|bordered|active|elidable):", body):
            continue
        obj = re.search(r'objectName: "([^"]*)"', body)
        ids = {obj.group(1) if obj else "", label.group(1).strip().strip('"')}
        if ids & ALLOWED.get(name, set()) or "*" in ALLOWED.get(name, set()):
            continue
        bad.append(f"{name}:{line} {label.group(1).strip()[:60]}")
if not seen:
    sys.exit("FAIL (buttons): no buttons found")
if bad:
    sys.exit("FAIL (buttons): a word without a border:\n  " + "\n  ".join(bad))
print(f"buttons ok ({seen})")
