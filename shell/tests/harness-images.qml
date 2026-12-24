import QtQuick
import Quickshell
import qs.Commons

// #197: model text must not load images. The five Markdown views get text with images written in several ways, each
// with its own path on the stub at MEETINGAI_IMAGES; smoke.sh checks which paths were asked for. IMAGES {...} says
// which views showed their text and which links they hold.
ShellRoot {
    id: root
    readonly property string base: Quickshell.env("MEETINGAI_IMAGES")
    property int phase: 0
    property var out: ({})
    function md(view) {
        var u = root.base + "/" + view + "/";
        return "VIEW-" + view + " [plain](https://example.com/" + view + ") and <https://example.com/auto-" + view + ">\n\n"
            + "![a](" + u + "inline) ![b](" + u + "titled \"t\") ![c][ref]\n\n[ref]: " + u + "reference\n\n"
            + "<img src=\"" + u + "html\">\n\nText <img src='" + u + "inline-html'> and \\`![d](" + u + "backtick)\\`\n\n"
            // the folded answer and capHeadings strip ** and `: what is left must not be an image
            + "!**[e](" + u + "bold)** !`[f](" + u + "code)`\n\n## !**[g](" + u + "heading)\n";
    }
    function walk(it, test, depth) {
        if (!it || (depth || 0) > 60) return null;
        if (test(it)) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = root.walk(kids[i], test, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function named(name) { return root.walk(overlay.geometryRoot(), function(it) { return it.objectName === name; }); }
    function shownText(view) { return root.walk(overlay.geometryRoot(), function(it) { return it.visible && typeof it.linkAt === "function" && it.textFormat === Text.MarkdownText && String(it.text).indexOf("VIEW-" + view) >= 0; }); }
    // #216: click links in an answer; the client's opener below collects what would open, nothing does.
    function clickLinks(view) {
        const t = root.shownText(view);
        if (t) ["file:///etc/hostname", "obsidian://new?name=x", "mailto:a@example.com", "//example.com/x", "https://example.com/ok"].forEach(function(l) { t.linkActivated(l); });
    }
    function record(view) {
        var t = root.shownText(view);
        var links = {};
        if (t) for (var y = 6; y < Math.min(t.height, 90); y += 10) for (var x = 4; x < t.width; x += 12) { var l = t.linkAt(x, y); if (l) links[l] = true; }
        root.out[view] = { shown: !!t && t.height > 0, links: Object.keys(links).sort() };
    }
    Overlay { id: overlay; Component.onCompleted: overlay.open("{}") }
    // The control: plain Markdown with no protection must reach the stub, or the test proves nothing.
    FloatingWindow {
        visible: true
        Text { textFormat: Text.MarkdownText; text: "![control](" + root.base + "/control)" }
    }
    Timer {
        interval: 700; repeat: true; running: true
        onTriggered: {
            root.phase++;
            var c = root.walk(overlay, function(it) { return typeof it.stripCites === "function" && it.transcript !== undefined; });
            var lib = root.walk(overlay.geometryRoot(), function(it) { return typeof it.selectById === "function" && it.askCard !== undefined; });
            var panel = root.named("itemsPanel");
            if (root.phase === 3) {
                root.out.opened = [];
                c.opener = function(url) { root.out.opened.push(url); };
                c.addRow("answer", "", root.md("row"), false, 3);
                c.now = { turn: 4, question: "q", automatic: false, asker: "", provider: "claude-sub", model: "m", body: root.md("now") };
                panel.lastTime = { meeting: "m1", title: "Earlier", started_at: "2026-10-20 10:00:00", recap: root.md("recap"), items: [] };
                overlay.lastOpen = true;
                overlay.itemsOpen = true;
            } else if (root.phase === 4) {
                var toggle = root.walk(overlay.geometryRoot(), function(it) { return it.objectName === "answerToggle" && it.visible; });
                if (toggle) toggle.clicked();
            } else if (root.phase === 6) {
                root.record("now"); root.record("row"); root.record("recap");
                root.clickLinks("now"); root.clickLinks("row");
                overlay.geometryRoot().grabToImage(function(r) { r.saveToFile(Quickshell.env("MEETINGAI_IMAGES_SHOT") + "-1.png"); });
            } else if (root.phase === 7) {
                overlay.showLibrary("restore");
            } else if (root.phase === 9) {
                lib.selectById("1");
            } else if (root.phase === 12) {
                lib.notes = root.md("notes");
                lib.notesPhase = "ready";
                lib.askCard = { question: "q", answer: root.md("ask"), sources: [], searched: 1, provider: "claude-sub", cloud: true, error: "" };
            } else if (root.phase === 14) {
                root.record("notes"); root.record("ask");
                root.clickLinks("ask");
                overlay.geometryRoot().grabToImage(function(r) { r.saveToFile(Quickshell.env("MEETINGAI_IMAGES_SHOT") + "-2.png"); });
            } else if (root.phase === 16) {
                console.log("IMAGES " + JSON.stringify(root.out));
                Qt.quit();
            }
        }
    }
}
