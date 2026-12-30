import QtQuick
import Quickshell

// For tests/log.sh (#254): the transcript as a log, the status line, and what stays visible at large text.
// "LOG {json}" is the result; every check gets its own key.
ShellRoot {
    id: root
    property var out: ({ least: {}, folds: {} })
    property int n: 0
    property var card: null
    property var c: null
    Overlay { id: overlay; Component.onCompleted: overlay.open("{}") }

    function all(it, test, list) {   // visible items only
        if (!it || it.visible === false) return list;
        if (test(it)) list.push(it);
        const kids = it.children || [];
        for (let i = 0; i < kids.length; i++) root.all(kids[i], test, list);
        return list;
    }
    function named(name, from) { return root.all(from || root.card, function(i) { return i.objectName === name; }, []); }
    function find(name, from) { return root.named(name, from)[0] || null; }
    function texts(words) { return root.all(root.card, function(i) { return typeof i.text === "string" && i.text.indexOf(words) >= 0; }, []).length; }
    function having(it, name) {
        if (!it) return null;
        if (typeof it[name] === "function") return it;
        const kids = it.children || [];
        for (let i = 0; i < kids.length; i++) { const f = root.having(kids[i], name); if (f) return f; }
        return null;
    }
    function x(it) { return Math.round(it.mapToItem(root.card, 0, 0).x * 10) / 10; }
    function top(it) { return it.mapToItem(root.card, 0, 0).y; }
    function bottom(it) { return it.mapToItem(root.card, 0, it.height).y; }
    function clipper(it) { let p = it.parent; while (p && !p.clip) p = p.parent; return p; }
    function edges(name) { return Array.from(new Set(root.named(name).map(root.x))); }
    function state(over) { root.c.state = Object.assign({}, root.c.state, over); }
    function mode(m) { root.c.settings = Object.assign({}, root.c.settings, { meeting_mode: m }); }
    function now(over) { root.c.now = Object.assign({ turn: 90, question: "What should I say?", automatic: false, asker: "You", provider: "claude-sub", model: "sonnet", body: "", error: "" }, over); }
    function keys() { return root.named("statusKey").map(function(k) { return k.text; }).join("|"); }
    function row(who, speaker, body, t0, x) { root.c.addRow(who, speaker, body, false, -1, t0, t0, x); }
    readonly property string answer: Array(30).fill("Name the owner, the date and the open risk.").join("\n\n")
    property string longLine: ""
    readonly property string words: "Before we close, I want to know who owns the alert for the slow consumer, and by when the new limit is live in both regions. "
    readonly property string longName: "Maximiliana Featherstonehaugh"

    // The last line of the talk: is its speaker, and are two whole lines of its text, inside the list?
    function lastLine(tag) {
        const r = root.named("logRow").filter(function(i) { return root.all(i, function(k) { return k.text === root.longLine; }, []).length > 0; }).pop();
        const t = r ? root.find("rowText", r) : null, l = r ? root.find("bubbleLabel", r) : null, v = t ? root.clipper(t) : null;
        const lines = t ? t.lineCount : 0, h = t ? t.contentHeight / lines : 0;
        const seen = v ? Math.floor((Math.min(root.bottom(v), root.bottom(t)) - Math.max(root.top(v), root.top(t)) + 1) / h) : 0;
        const ok = !!v && lines >= 2 && seen >= 2 && root.top(l) >= root.top(v) - 1 && root.bottom(l) <= root.bottom(v) + 1;
        const p = root.find("nowPanel"), items = root.find("itemsPanel");
        root.out.least[tag] = ok || ("lines " + lines + " seen " + seen + " list " + (v ? Math.round(v.height) : 0) + " now " + (p ? Math.round(p.height) : 0) + " panel " + (items ? Math.round(items.height) : 0));
        if (p) root.out.least[tag + " answer"] = p.answerRoom >= p.answerLine * 2 - 1 || Math.round(p.answerRoom);
    }

    property var steps: [
        function() {
            root.card = overlay.geometryRoot(); root.c = root.having(overlay, "updateQuestion");
            root.mode("interview"); root.state({ recording: true }); root.c.answering = false; root.now({}); root.c.suggestions = [];
            root.c.transcript.clear();
            root.row("system", "Priya", "Thanks for joining.", 12, { lineId: "a1", speakerKey: "s1", bookmarked: true });
            root.row("mic", "", "Glad to be here.", 65, { lineId: "a2", edited: true, heard: "Clad to be here" });
            root.row("room", "", "Coffee is ready.", 70, { lineId: "a3" });
            root.row("asked", "", "What should I say?", 75);
            root.row("system", root.longName, "Then let us start.", 3700, { lineId: "a4", speakerKey: "them", unsaved: "x" });
            root.row("system", "", "Fine with me.", 3705, { lineId: "a5" });
            root.row("notice", "", "An agent started recording");
        },
        function() {
            root.out.rows = root.named("logRow").length;
            root.out.names = root.named("bubbleLabel").map(function(l) { return l.text; }).join("|");
            root.out.times = root.named("rowTime").map(function(l) { return l.text; }).join("|");
            root.out.nameEdges = root.edges("bubbleLabel").length; root.out.textEdges = root.edges("rowText").length; root.out.timeEdges = root.edges("rowTime").length;
            root.out.textRight = root.named("rowText").length > 0 && root.x(root.find("rowText")) > root.x(root.find("bubbleLabel"));
            root.out.level = root.named("logRow").every(function(r) { return Math.abs(root.top(root.find("bubbleLabel", r)) - root.top(root.find("rowText", r))) < 0.5; });
            const long = root.named("bubbleLabel").filter(function(l) { return l.text === root.longName; })[0], tip = long ? root.find("renameLabel", long) : null;
            root.out.longCut = !!long && long.truncated && !!tip && tip.tip.indexOf(root.longName) >= 0 && tip.tip.indexOf("All remote speakers") >= 0;
            root.out.marks = [root.named("bookmarkStar").length, root.named("editedMark").length, root.named("unsavedMark").length].join();
            const notice = root.all(root.card, function(i) { return i.text === "An agent started recording"; }, [])[0];
            root.out.notice = !!notice && notice.font.italic && root.find("errorMark", notice) === null;
            // one left edge
            const ask = function(w) { const i = root.all(root.card, function(k) { return k.text === w; }, [])[0]; return i ? root.x(i) : -1; };
            root.c.suggestions = ["First one"];
            root.out.edges = [notice ? root.x(notice) : -1, root.x(root.find("logRow")), root.x(root.find("nowPanel")), ask("Ask next"), root.x(root.find("statusState"))].join();
            root.out.keys1 = root.keys();
            root.c.suggestions = ["First one", "Second one"]; root.out.keys2 = root.keys();
            root.c.suggestions = ["First one", "Second one", "Third one"]; root.out.keys3 = root.keys();
            root.out.askRow = Array.from(new Set(root.named("suggestion").map(root.top))).length;
            root.c.quote = { line: "a1", label: "Priya" }; root.out.keysQuote = root.keys(); root.c.quote = null;
            root.state({ capture: true }); root.out.keysCapture = root.keys(); root.state({ capture: false });
            root.now({ body: "Say it." });
            root.out.state = root.find("statusState").text; root.out.model = root.find("statusModel").text;
            root.out.once = [root.texts("Ready"), root.texts("claude-sub sonnet"), root.texts(overlay.elapsed), root.texts("F1")].join();
            root.out.time = root.find("statusTime").text === overlay.elapsed && root.texts("REC") === 1;
            root.out.spoken = /Stop recording, \d+ minutes/.test(root.find("record").Accessible.name);
            root.now({ error: "no reply" }); root.out.failed = root.find("statusState").text + root.named("errorMark", root.find("statusState")).length;
            root.now({ body: "Say it." });
            const r = root.named("logRow")[0], more = root.find("rowMore", r); more.clicked();
            root.out.actions = ["copyLine", "correctLine", "bookmarkLine", "askLine"].every(function(a) { return root.find(a, r) !== null; }); more.clicked();
            root.find("rowMore", r).clicked(); root.find("correctLine", r).clicked(); root.out.keysCorrect = root.find("correctInput", r) !== null && root.keys(); root.find("composerInput").forceActiveFocus();
            overlay.pickerSeen("attach", true); root.out.keysPicker = root.keys(); overlay.pickerSeen("attach", false);
            overlay.showLibrary("restore"); root.out.keysLibrary = root.keys(); root.out.libraryState = root.find("statusState") !== null; overlay.library = false;
            root.state({ recording: false, finishing: true }); root.out.finishing = root.texts("Finishing") === 1 && root.find("statusTime") === null; root.state({ recording: true, finishing: false });
            root.c.lineRequested("a1");
        },
        function() { root.out.flash = root.named("logRow").filter(function(r) { return r.border.width === 2; }).length; },
        function() { root.c.setSetting("text_scale", 160); },
        function() {
            root.out.folds.s160 = root.edges("rowText").join();
            root.out.timesWhole = root.named("rowTime").length === 5 && root.named("rowTime").every(function(t) { return t.contentWidth <= t.width + 0.5; });
            root.out.wide = root.named("rowText").every(function(t) { return t.contentWidth <= t.width + 0.5 && root.x(t) + t.width <= root.x(t.parent.parent) + t.parent.parent.width; });
            root.out.beside160 = root.x(root.find("rowText")) > root.x(root.find("bubbleLabel"));
            overlay.live = { x: 100, y: 100, w: 640, h: 700, sized: true };   // folds at 160%, not at 100%
        },
        function() {
            root.out.folds.small = root.edges("rowText").join();
            root.out.foldedAbove = root.named("logRow").every(function(r) { return root.bottom(root.find("bubbleLabel", r)) <= root.top(root.find("rowText", r)) + 1; });
            root.out.wideSmall = root.named("rowText").every(function(t) { return t.contentWidth <= t.width + 0.5; });
            root.out.keysSmall = root.keys(); root.out.stateSmall = root.find("statusState").truncated === false;
            root.c.setSetting("text_scale", 100);
        },
        function() {
            root.out.unfolded100 = root.x(root.find("rowText")) > root.x(root.find("bubbleLabel"));
            root.c.setSetting("text_scale", 160);
            root.c.suggestions = ["Who owns the alert?", "What is the retry policy?", "How do you replay?"]; root.now({ body: root.answer });
            overlay.live = { x: 100, y: 100, w: 520, h: 420, sized: true };
        },
        function() {   // the smallest window: less is shown, but no size turns negative
            root.out.smallest = root.all(root.card, function(i) { return i.height < 0; }, []).length === 0 && root.bottom(root.find("statusState")) <= root.card.height;
            overlay.live = null; 
            root.now({ body: root.answer }); root.c.suggestions = ["Who owns the alert?", "What is the retry policy?", "How do you replay?"];
        }
    ].concat([100, 150, 160].reduce(function(list, s) {
        return list.concat([
            function() { root.c.setSetting("text_scale", s); },
            function() {
                root.mode("interview");
                root.longLine = root.words.repeat(4);   // taller than the list at large text: its end is shown, and its speaker stays
                root.row("system", "Priya", root.longLine, 3710 + s, { lineId: "b" + s, speakerKey: "s1" });
                root.clipper(root.find("rowText")).follow = true;
            },
            function() { root.lastLine("live " + s); root.mode("team_meeting"); },
            function() { root.lastLine("team " + s); root.c.viewingPast = true; },
            function() { root.lastLine("past " + s); root.c.viewingPast = false; root.mode("interviewer"); root.c.cand = { candidate: { id: "c1", name: "Dana" }, documents: [], questions: [1, 2, 3, 4, 5, 6].map(function(i) { return { id: "q" + i, text: "Question number " + i, status: "planned", note: "" }; }) }; },
            function() { root.lastLine("interviewer " + s); }
        ]);
    }, [])).concat([function() { console.log("LOG " + JSON.stringify(root.out)); Qt.quit(); }])
    Timer { interval: 5000; running: true; onTriggered: stepper.start() }
    Timer { id: stepper; interval: 600; repeat: true; onTriggered: { if (root.n < root.steps.length) root.steps[root.n++](); } }
}
