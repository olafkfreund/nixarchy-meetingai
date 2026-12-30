import QtQuick
import Quickshell

// For tests/states.sh (#253): digits, keys, state words, error marks, header meters, question notes and the places where
// something was drawn over text. "DO <words>" asks the script to press keys (or to stop the daemon); "STATES {json}" is the result.
ShellRoot {
    id: root
    property var out: ({})
    property int n: 0
    property var card: null
    property var c: null
    property string wasAsked: ""
    Overlay { id: overlay; Component.onCompleted: overlay.open("{}") }
    TextMetrics { id: hintText }

    function all(it, test, list) {   // visible items only
        if (!it || it.visible === false) return list;
        if (test(it)) list.push(it);
        const kids = it.children || [];
        for (let i = 0; i < kids.length; i++) root.all(kids[i], test, list);
        return list;
    }
    function find(name, from) { return root.all(from || root.card, function(i) { return i.objectName === name; }, [])[0] || null; }
    function shows(words) { return root.all(root.card, function(i) { return typeof i.text === "string" && i.text.indexOf(words) >= 0; }, []).length > 0; }
    function having(it, name) {
        if (!it) return null;
        if (typeof it[name] === "function") return it;
        const kids = it.children || [];
        for (let i = 0; i < kids.length; i++) { const f = root.having(kids[i], name); if (f) return f; }
        return null;
    }
    function left(it) { return it.mapToItem(root.card, 0, 0).x; }
    function right(it) { return it.mapToItem(root.card, it.width, 0).x; }
    function clipper(it) { let p = it.parent; while (p && !p.clip) p = p.parent; return p; }
    function box() { return root.find("composerInput"); }
    function ask(words) { console.log("DO " + words); }
    function now(over) { root.c.now = Object.assign({ turn: 90, question: "", automatic: false, asker: "You", provider: "", model: "", body: "", error: "" }, over); }
    function field(id) { return root.all(root.card, function(i) { return i.objectName === "evidenceNote" && i.questionId === id; }, [])[0] || null; }
    function noteButton(id) { return root.all(root.card, function(i) { return i.objectName === "noteButton" && i.questionId === id; }, [])[0] || null; }
    function question(test) { return root.c.cand.questions.filter(test)[0] || null; }
    property string empty: ""   // a question without a note
    property string other: ""
    property string stored: ""
    property string noted: ""   // a question with a note

    property var steps: [
        function() { root.card = overlay.geometryRoot(); root.c = root.having(overlay, "updateQuestion"); root.c.state = Object.assign({}, root.c.state, { recording: true }); root.c.suggestions = []; root.box().text = ""; root.ask("type 2027"); },
        function() { root.out.digits = root.box().text; root.box().text = ""; root.c.suggestions = ["First one", "Second one"]; root.ask("type 3"); },
        function() { root.out.third = root.box().text; root.box().text = ""; root.c.suggestions = ["First one", "Second one"]; root.ask("type 2"); },
        function() { root.out.second = root.box().text === "" && root.c.now.question === "Second one"; root.box().text = "half a question"; root.ask("key F1"); },
        function() { root.out.sheet = overlay.previewText; root.wasAsked = root.c.now.question; root.ask("key Return"); },
        function() {   // Enter and digits stay with the sheet
            root.out.behind = root.box().text + "|" + (root.c.now.question === root.wasAsked) + "|" + (overlay.previewText !== "");
            root.box().text = ""; root.c.suggestions = ["First one", "Second one"];
            root.ask("type 1");
        },
        function() { root.out.digitBehind = root.c.now.question === root.wasAsked && root.box().text === ""; root.ask("key Escape"); },
        function() {
            const mine = root.all(root.card, function(i) { return i.objectName === "logRow"; }, []);
            root.out.bubbles = mine.length > 0 && mine.every(function(i) { return root.left(i) % 1 === 0; });
            root.out.sheetClosed = overlay.previewText === "" && root.box() !== null && root.box().focus;
            root.c.setSetting("text_scale", 150);
        },
        function() {
            const b = root.box();
            hintText.font = b.font; hintText.text = b.placeholderText;
            root.out.hint = root.all(root.card, function(i) { return i.objectName === "statusKey"; }, []).map(function(i) { return i.text; }).join("|");   // the status line names F1 (#254)
            root.out.hintFits = hintText.advanceWidth <= b.width - b.leftPadding - b.rightPadding;
            root.c.setSetting("text_scale", 100);
        },
        function() {   // the state words
            const was = Object.assign({}, root.c.state, { recording: true }), words = [];
            root.c.answering = false; root.now({});
            root.c.state = Object.assign({}, was, { recording: false }); words.push(overlay.status);
            root.c.state = was; words.push(overlay.status);
            root.c.answering = true; words.push(overlay.status);
            root.now({ body: "Some words" }); words.push(overlay.status);
            root.c.answering = false; words.push(overlay.status);
            root.now({ error: "no reply" }); words.push(overlay.status);
            root.out.words = words.join(",");
        },
        function() {
            const e = root.find("nowError");
            root.out.errorMark = !!e && e.failed === true && root.find("errorMark", e) !== null;
            const note = root.having(root.card, "restoreNote");   // one line, first with good news and then with bad
            note.noteStatus = "Noted";
            const line = root.find("noteCaption");
            root.out.plainMark = !line || line.text !== "Noted" || root.find("errorMark", line) !== null;
            note.noteStatus = "Error: not saved";
            root.out.noteMark = root.find("errorMark", line) !== null && line.opacity === 1;
            note.noteStatus = "";
            root.now({});
            const head = root.find("record").parent;
            root.out.icons = root.find("mic", head).opacity + "," + root.find("system", head).opacity;
            for (let i = 0; i < 8; i++) root.c.levels(1, 0);
            const loud = root.find("meter_mic", head), quiet = root.find("meter_system", head);
            const last = function(m) { return m ? root.all(m, function(i) { return i.objectName === "bar" + (m.bars - 1); }, [])[0].height : -1; };
            root.out.meterMoves = last(loud) > last(quiet);
            root.c.state = Object.assign({}, root.c.state, { mic: false });
            root.out.meterFlat = last(loud) === 2;
            root.c.state = Object.assign({}, root.c.state, { mic: true });
        },
        function() {   // the question bank
            root.empty = String((root.question(function(q) { return !q.note && q.status === "planned"; }) || {}).id);
            root.noted = String((root.question(function(q) { return !!q.note; }) || {}).id);
            const bar = root.find("itemsBar"), last = root.all(root.card, function(i) { return i.text === "Skipped"; }, [])[0];
            root.out.barClear = !!bar && !!last && root.right(last) <= root.left(bar) + 0.5; root.out.barAt = [last ? root.right(last) : -1, bar ? root.left(bar) : -1].join(" ");
            root.out.reviewed = root.shows("4 of 8 reviewed");
            const cand = root.c.cand;
            root.c.cand = Object.assign({}, cand, { questions: cand.questions.map(function(q) { return q.id === root.empty ? Object.assign({}, q, { status: "asked" }) : q; }) });
            root.out.recount = root.shows("5 of 8 reviewed");
            root.c.cand = cand;
            root.out.noteHidden = root.field(root.empty) === null && root.field(root.noted) !== null;
            const b = root.noteButton(root.empty);
            if (b) b.clicked();
            root.ask("note");
        },
        function() {   // the list is built again, in another order, while the note is being typed
            root.out.typed = (root.field(root.empty) || {}).text || "";
            const qs = root.c.cand.questions.slice().reverse();
            root.c.cand = Object.assign({}, root.c.cand, { questions: qs });
        },
        function() {
            const f = root.field(root.empty);
            root.out.survived = f ? f.text : "";
            root.out.unsent = root.question(function(q) { return q.id === root.empty; }).note || "";
            root.box().forceActiveFocus();
        },
        function() {
            root.out.saved = root.question(function(q) { return q.id === root.empty; }).note;
            root.field(root.noted).forceActiveFocus();
            root.ask("empty");
        },
        function() { root.box().forceActiveFocus(); },
        function() {   // the daemon refuses a changed note
            root.out.cleared = root.question(function(q) { return q.id === root.noted; }).note;
            root.other = String((root.question(function(q) { return !!q.note && q.id !== root.empty; }) || {}).id);
            root.stored = root.question(function(q) { return q.id === root.other; }).note;
            const f = root.field(root.other);
            f.forceActiveFocus(); f.text = "[refuse] mine"; f.textEdited();
            f.editingFinished();   // by hand: the window has no keyboard focus between two wtype calls
        },
        function() {   // the stored note is back and the typed text is in the error; then someone else clears it during a change
            root.out.refused = (root.field(root.other) || {}).text === root.stored && root.shows("[refuse] mine");
            const f = root.field(root.other);
            f.forceActiveFocus(); f.text = "mine"; f.textEdited();
            root.c.cand = Object.assign({}, root.c.cand, { questions: root.c.cand.questions.map(function(q) { return q.id === root.other ? Object.assign({}, q, { note: "" }) : q; }) });
        },
        function() {
            const f = root.field(root.other);
            root.out.kept = f ? f.text : "hidden";
            root.c.cand = Object.assign({}, root.c.cand, { questions: root.c.cand.questions.filter(function(q) { return q.id !== root.other; }) });
        },
        function() { overlay.showLibrary("restore"); },
        function() { const r = root.find("openNotes"); if (r) r.clicked(); },
        function() {
            const bar = root.find("selectedBar"), first = bar ? root.all(bar.parent, function(i) { return i.text === "Meeting"; }, [])[0] : null;
            root.out.rowInset = !!first && root.left(first) >= root.right(bar) + 2;
            overlay.showLibrary("profiles");
        },
        function() {
            const b = root.find("aboutText"), clip = b ? root.clipper(b) : null;
            root.out.boxEdge = clip ? [root.left(b), root.right(b), root.right(clip), root.right(root.find("profileName").parent)].map(function(x) { return Math.round(x * 100) / 100; }).join(" ") : "";
            root.out.boxInside = !!clip && root.right(b) <= root.right(clip) && root.left(b) % 1 === 0;
            overlay.library = false;
            root.c.answering = false; root.now({});
            root.ask("stop");
        },
        function() {},
        function() {
            root.out.away = overlay.status;
            root.out.awayCard = root.find("nowPanel") !== null;
            // team mode, with a question on its way when the daemon went: its error and Retry stay
            const set = root.c.settings;
            root.c.settings = Object.assign({}, set, { meeting_mode: "team_meeting" });
            root.now({ turn: -1, question: "A question", error: "disconnected" });
            root.out.awayRetry = overlay.team && root.find("nowPanel") !== null;
            root.c.settings = set;
            root.now({});
            root.out.awayPress = root.shows("Press record to start");
            root.out.awayTwice = root.shows("Error: not connected") && root.shows("daemon is not running");
            root.out.awaySays = root.shows("Error: not connected") || root.shows("daemon is not running");
            console.log("STATES " + JSON.stringify(root.out));
            Qt.quit();
        }
    ]
    Timer {
        interval: 9000; running: true   // the live answer and its suggestions have arrived
        onTriggered: stepper.start()
    }
    Timer { id: stepper; interval: 650; repeat: true; onTriggered: { if (root.n < root.steps.length) root.steps[root.n++](); } }
}
