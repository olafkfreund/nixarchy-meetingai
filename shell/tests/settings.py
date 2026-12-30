#!/usr/bin/env python3
"""Every setting the daemon keeps has one place in the Library's Settings tab (#255).

usage: settings.py
"""
import os, re, sys

top = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
rust = open(top + "/src/core/models/settings.rs").read()
qml = open(top + "/shell/Library.qml").read()
session = open(top + "/src/daemon/session.rs").read()


def quoted(text):
    return re.findall(r'"([a-z_]+)"', text)


names = dict(re.findall(r'const ([A-Z_]+): &str = "([a-z_]+)"', rust))
pairs = rust[rust.index("fn pairs("):]
pairs = pairs[:pairs.index("\n    }\n")]
kept = [a or names[b] for a, b in re.findall(r'\(\s*(?:"([a-z_]+)"|keys::([A-Z_]+)),', pairs)]
count = int(re.search(r"String\); (\d+)\]", pairs)[1])
managed = quoted(re.search(r"MANAGED_SETTINGS: .*?= \[(.*?)\];", session, re.S)[1])   # the daemon does not list them
own = quoted(re.search(r"var ownControl: \[(.*?)\]", qml)[1])   # a control of their own in a group
groups = [k for keys in re.findall(r'\{ name: "[^"]+", keys: \[(.*?)\]', qml) for k in quoted(keys)]
words = " ".join(re.findall(r'\{ name: "[^"]+", keys: \[.*?\], words: "(.*?)"', qml))
shown = own + ["chat_provider", "chat_model", "live_provider", "live_model", "response_pace"]   # controls: the search must know their keys
window = [k for k in kept if k.startswith(("overlay_", "compact_"))]   # where the window stands

bad = []
if len(kept) != count:
    bad.append(f"read {len(kept)} of {count} settings: this lint no longer understands settings.rs")
placed = managed + own + groups + window
bad += [f"{k} is in no group of Library.qml" for k in kept if k not in placed]
bad += [f"{k} has two places" for k in sorted(set(placed)) if placed.count(k) > 1]
bad += [f"{k} is not a setting of the daemon" for k in own + groups if k not in kept]
bad += [f"the search does not find the control of {k}" for k in shown if k.replace("_", " ") not in words]
fade = int(re.search(r"duration: (\d+)", open(top + "/shell/FadeIn.qml").read())[1])
if fade > 150:
    bad.append(f"a fade of {fade} ms, at most 150")
if bad:
    sys.exit("FAIL (settings): " + "; ".join(bad))
print(f"settings lint ok ({len(groups)} rows)")
