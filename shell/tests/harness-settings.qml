import QtQuick
import QtTest
import Quickshell
import qs.Commons

// For tests/settings.sh (#255): the Meetings tab, the settings in groups, and the fade.
// "DO key X" asks the script for a key press; "SETTINGS {json}" is the result.
ShellRoot {
    id: root
    property var out: ({ opened: [], threw: [] })
    property int n: 0
    property var card: null
    property var c: null
    property var lib: null
    property var kept: null      // the switch whose place and focus are watched
    property real keptAt: 0
    TestEvent { id: mouse }   // a real pointer event, so what covers a button counts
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
    function shows(words) { return root.all(root.card, function(i) { return typeof i.text === "string" && i.text.indexOf(words) >= 0; }, []).length > 0; }
    function having(it, name) {
        if (!it) return null;
        if (typeof it[name] === "function") return it;
        const kids = it.children || [];
        for (let i = 0; i < kids.length; i++) { const f = root.having(kids[i], name); if (f) return f; }
        return null;
    }
    function ask(words) { console.log("DO " + words); }
    function y(it) { return Math.round(it.mapToItem(root.card, 0, 0).y * 10) / 10; }
    function setting(name, label) { return root.named(name).find(function(i) { return i.accessibleName === label; }) || null; }
    function rows() { return root.named("settingRow").map(function(r) { return r.key; }); }
    function heads() { return root.named("settingsHeading").map(function(h) { return h.text; }).join("|"); }
    function scroller(it) { let p = it; while (p && p.contentY === undefined) p = p.parent; return p; }
    function press(it) { mouse.mouseClick(it, it.width / 2, it.height / 2, Qt.LeftButton, Qt.NoModifier, -1); }
    function row(name) { return root.find(name); }   // openNotes: the first meeting, openChat: the first chat
    function menu(name) { const r = root.row(name); root.press(root.find("rowMore", r)); return root.find("openSession", r); }
    function opened() { let last = ""; for (let i = 0; i < root.c.transcript.count; i++) last += root.c.transcript.get(i).body; root.out.opened.push(overlay.library ? "closed" : last.replace(/old a|old q of /g, "")); overlay.showLibrary("restore"); }
    function elsewhere(key, value) { root.c.send("settings.set", { key: key, value: value }); }   // as another client does it
    function now(over) { root.c.now = Object.assign({ turn: 90, question: "What should I say?", automatic: false, asker: "You", provider: "claude-sub", model: "sonnet", body: "", error: "" }, over); }

    // What an item does in the next 300 ms: its opacities and its places.
    property var watched: null
    property var opacities: []
    property var places: []
    function watch(it) { root.watched = it; root.opacities = []; root.places = []; sampler.ticks = 0; sampler.restart(); }
    function low() { return Math.min.apply(null, root.opacities); }
    function seen() { return root.opacities.some(function(o) { return o > 0 && o < 1; }) && root.opacities[root.opacities.length - 1] === 1; }
    function placed() { return new Set(root.places).size; }
    Timer {
        id: sampler
        property int ticks: 0
        interval: 12; repeat: true
        onTriggered: { root.opacities.push(root.watched.opacity); root.places.push(root.y(root.watched) + "," + Math.round(root.watched.x)); if (++ticks > 25) stop(); }
    }

    property var steps: [
        function() {
            root.card = overlay.geometryRoot(); root.c = root.having(overlay, "updateQuestion"); root.lib = root.having(root.card, "openMeeting");
            overlay.showLibrary("restore");
        },
        function() { root.out.tab = root.find("tab-restore").text; root.out.noRestore = !root.shows("Restore"); root.menu("openChat"); }, function() { root.press(root.find("openSession")); },
        function() { root.opened(); },
        function() { root.find("rowMore", root.row("openNotes")).forceActiveFocus(); root.ask("key Return"); },
        function() { root.ask("key Tab"); },
        function() { root.ask("key Return"); },
        function() { root.opened(); },
        function() { root.row("openChat").clicked(); },
        function() { root.press(root.find("openChatPage")); },
        function() { root.opened(); },
        function() { root.menu("openNotes"); }, function() { root.press(root.find("openSession")); },
        function() { root.opened(); },
        function() { root.row("openChat").clicked(); },
        function() { root.find("openChatPage").forceActiveFocus(); root.ask("key space"); },
        function() { root.opened(); },
        function() { root.lib.sessions = root.lib.sessions.concat([{ id: "gone", kind: "chat", title: "Old chat", updated_at: 1893400000000 }]); },
        function() { root.menu("openChat"); }, function() { root.press(root.find("openSession")); },
        function() { root.out.refused = overlay.library && root.shows("This session no longer exists."); overlay.showLibrary("settings"); },
        // Settings: one place each, under its heading
        function() {
            const r = root.rows();
            root.out.headings = root.heads();
            root.out.twice = r.filter(function(k, i) { return r.indexOf(k) !== i; }).join(",");
            root.out.noRow = r.filter(function(k) { return /^(voice_|text_scale|inactivity_)/.test(k); }).join(",");
            root.out.controls = ["chatProvider", "chatModel", "customModel", "liveProvider", "liveModel", "pace", "noContext", "inactivityMinutes", "textSize", "voiceCommandsToggle", "voiceCommandPhrase"].map(function(n) { return root.named(n).length; }).join(",");
            root.out.other = r[r.length - 1];
            root.find("search").text = "agents START";
        },
        function() { root.out.byLabel = root.rows().join(","); root.out.byLabelHeads = root.heads(); root.find("search").text = "text size"; },
        function() { root.out.byControl = root.rows().join(","); root.out.byControlHeads = root.heads(); root.out.byControlShown = root.named("textSize").length === 1 && root.named("pace").length === 0; root.find("search").text = "zebra"; },
        function() { root.out.none = root.named("settingsNone").length === 1 && root.heads() === ""; root.find("search").text = "voice_command_phrase"; },
        function() { root.out.byKeyHeads = root.heads(); root.find("search").text = ""; },
        function() { root.out.allBack = root.heads().split("|").length === 9; root.kept = root.scroller(root.named("settingToggle")[0]); root.kept.contentY = root.kept.contentHeight - root.kept.height; },
        // a switch by key, far down the list
        function() { root.kept = root.setting("settingToggle", "Mcp allow write"); root.kept.forceActiveFocus(); },
        function() { root.keptAt = root.scroller(root.kept).contentY; root.out.scrolled = root.keptAt > 0; root.ask("key space"); },
        function() {
            const t = root.setting("settingToggle", "Mcp allow write");
            root.out.switched = root.c.settings.mcp_allow_write === true && !!t && t.checked === true;
            root.out.focusKept = !!t && t.focus && t === root.kept;   // focus: the window itself lost the keyboard when wtype ended
            root.out.placeKept = !!t && Math.abs(root.scroller(t).contentY - root.keptAt) < 1;
        },
        // a field follows its setting, and keeps what is being typed
        function() { root.elsewhere("speech_language", "no"); },
        function() { const f = root.setting("settingField", "Speech language"); root.out.follows = f.text; f.forceActiveFocus(); root.elsewhere("speech_language", "da"); },
        function() { root.find("search").forceActiveFocus(); },
        function() { root.out.blurKeeps = root.c.settings.speech_language; const f = root.setting("settingField", "Speech language"); f.forceActiveFocus(); f.text = "sv"; root.elsewhere("speech_language", "fi"); },
        function() { root.out.draftKept = root.setting("settingField", "Speech language").text; root.find("search").forceActiveFocus(); },
        function() { root.out.draftSaved = root.c.settings.speech_language; const h = root.setting("settingField", "Audio keep hours"); h.forceActiveFocus(); h.text = "500"; root.find("search").forceActiveFocus(); },
        function() { root.out.refusedBack = root.setting("settingField", "Audio keep hours").text; root.elsewhere("audio_keep_hours", 48); const d = root.setting("settingField", "Capture delay seconds"); d.forceActiveFocus(); d.text = "900"; root.find("search").forceActiveFocus(); },
        function() { root.out.followsAgain = root.setting("settingField", "Audio keep hours").text; root.out.normalized = root.setting("settingField", "Capture delay seconds").text + "," + root.c.settings.capture_delay_seconds; overlay.library = false; },
        function() { overlay.library = true; root.watch(root.lib); },
        function() { root.out.libraryFades = root.seen() && root.placed() === 1; overlay.library = false; },
        // the fade: with the first words, once, and nothing moves
        function() { root.c.answering = true; root.now({}); },
        function() { root.watch(root.find("sweep")); },
        function() { root.out.sweepMoves = root.placed() > 5; root.now({ body: "First" }); root.watch(root.find("nowFlick")); },
        function() { root.out.fades = root.low() < 0.9; root.out.fadeSeen = root.seen(); root.out.fadePlace = root.placed(); root.now({ body: "First words" }); root.watch(root.find("nowFlick")); },
        function() { root.out.noRefade = root.low(); root.now({ turn: -2, body: "" }); root.now({ turn: -2, body: "Half an" }); },
        function() { root.now({ turn: 90, body: "Half an answer" }); root.watch(root.find("nowFlick")); },
        function() { root.out.takenUp = root.low(); overlay.nowOpen = false; },
        function() { overlay.nowOpen = true; root.watch(root.find("nowFlick")); },
        function() { root.out.openFades = root.seen(); root.c.answering = true; root.c.settings = Object.assign({}, root.c.settings, { meeting_mode: "general" }); overlay.itemsOpen = true; root.watch(root.find("itemsPanel")); },
        function() { root.out.panelFades = root.seen(); root.out.panelPlace = root.placed(); overlay.itemsOpen = false; root.c.settings = Object.assign({}, root.c.settings, { reduce_motion: true }); root.still(); },
        function() { root.stillPanel(); },
        function() { root.stillSweep(); },
        function() { root.stillDone("appStill"); root.c.settings = Object.assign({}, root.c.settings, { reduce_motion: false }); Style.reduceMotion = true; root.still(); },
        function() { root.stillPanel(); },
        function() { root.stillSweep(); },
        function() { root.stillDone("desktopStill"); root.done(); }
    ]
    // The same three looks with no motion wanted: an answer, a panel, the waiting bar.
    property var looks: []
    property int turn: 91
    function still() { root.now({ turn: ++root.turn }); root.now({ turn: root.turn, body: "Whole answer" }); root.watch(root.find("nowFlick")); }
    function stillPanel() { root.looks = [root.low()]; overlay.itemsOpen = true; root.watch(root.find("itemsPanel")); }
    function stillSweep() { root.looks.push(root.low()); overlay.itemsOpen = false; root.now({ turn: ++root.turn }); root.watch(root.find("sweep")); }
    function stillDone(name) { root.out[name] = root.looks.concat([root.placed() === 1]).join(","); }
    function done() { root.out.opened = root.out.opened.join(","); console.log("SETTINGS " + JSON.stringify(root.out)); Qt.quit(); }

    Timer { interval: 2500; running: true; onTriggered: stepper.start() }
    Timer {
        id: stepper
        interval: 600; repeat: true
        onTriggered: {
            if (root.n >= root.steps.length) return;
            try { root.steps[root.n](); } catch (e) { root.out.threw.push("step " + root.n + " " + e); if (root.n === root.steps.length - 1) root.done(); }
            root.n++;
        }
    }
}
