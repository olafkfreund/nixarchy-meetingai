import QtQuick
import Quickshell

// Desktop polish (#127): copy buttons (answer while streaming, a line, a shortened line, notes), then the
// notes-ready notification: dismiss, Copy, a refused Copy, local and missing flags, non-final and failed
// casts, Open for a meeting outside the list and for a listed one, a single-action offer (keep), and idle
// inhibit on its own surface while recording, with the overlay closed and no bar.
// The fake (--desktop) streams one plain line, one shortened line and an answer with no answer.done.
// Then the compact view (#138): the key on a closed overlay, toggling, payloads that force full, and
// each view's geometry. Phases are 400 ms apart.
ShellRoot {
    id: root
    property int phase: 0
    property var out: ({})
    function find(it, name, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.objectName === name) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = find(kids[i], name, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function findAll(it, name, acc, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return acc;
        if (it.objectName === name) acc.push(it);
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) findAll(kids[i], name, acc, (depth || 0) + 1);
        return acc;
    }
    function rowItem(it, lineId, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.lineId === lineId) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = rowItem(kids[i], lineId, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function texts(it, depth) {
        if (!it || (depth || 0) > 60) return "";
        var s = typeof it.text === "string" ? it.text : "", kids = it.children || [];
        for (var i = 0; i < kids.length; i++) s += " " + texts(kids[i], (depth || 0) + 1);
        return s;
    }
    function ready(meeting, extra) { return Object.assign({ event: "notes.updated", meeting: meeting, status: "ready", final: true }, extra || {}); }
    // The stub prints `action` for the next notification, then the daemon casts `event`.
    function scenario(action, event) { tc.send("test.action", { id: action }, function() { tc.send("test.cast", { event: event }); }); }
    function click(it) { if (it) it.clicked(); return !!it; }
    function clip() { return String(Quickshell.clipboardText); }
    function lineButton(card, lineId, name) { var r = root.rowItem(card, lineId); return r ? root.find(r, name) : null; }
    function overlayClient(it, depth) {   // the overlay's own Client (setSetting reaches its settings)
        if (!it || (depth || 0) > 60) return null;
        if (typeof it.openLine === "function" && it.transcript !== undefined) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = overlayClient(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function briefShown(card) {   // the brief header, the drawer and the panel are visible with a usable height
        var h = root.find(card, "briefHeader"), d = root.find(card, "lastDrawer"), p = root.find(card, "itemsPanel");
        return !!h && h.height > 0 && !!d && d.height > 0 && !!p && p.height > 40;
    }
    function shownTexts(it, depth) {   // like texts(), visible items only
        if (!it || !it.visible || (depth || 0) > 60) return "";
        var s = typeof it.text === "string" ? it.text : "", kids = it.children || [];
        for (var i = 0; i < kids.length; i++) s += " " + shownTexts(kids[i], (depth || 0) + 1);
        return s;
    }
    function textOf(card, name) { var t = root.find(card, name); return t ? String(t.text) : null; }
    function openNotes(card, title) {
        var all = root.findAll(card, "openNotes", []);
        for (var i = 0; i < all.length; i++) if (String(all[i].accName).indexOf(title) >= 0) { all[i].clicked(); return true; }
        return false;
    }

    property var micMeter: null
    property var sysMeter: null
    function levels(pairs) { for (var i = 0; i < pairs.length; i++) tc.send("test.cast", { event: { event: "levels", mic: pairs[i][0], system: pairs[i][1] } }); }
    function bars(meter) {   // bar0..bar23 heights, in order; [] when hidden
        var out = [];
        for (var i = 0; i < 24; i++) { var b = root.find(meter, "bar" + i); if (!b) return out; out.push(b.height); }
        return out;
    }
    property var summoned: []
    property int briefFrom: 0
    property int briefCount: 0
    QtObject {   // stand-in for the shell: summon hands the payload to the overlay's open(), as Omarchy's shell does
        id: shellStub
        property int hides: 0
        function summon(id, payload) { root.summoned.push(payload); overlay.open(payload); return true; }
        function toggle(id, payload) { return true; }
        // As Omarchy's shell does: hide() calls the panel's close() back (#162).
        function hide(id) { shellStub.hides++; overlay.close(); return true; }
    }
    property int base: 0
    property var opts: []
    property real pendingH: 0
    property real shortH: 0
    property real longH: 0
    property bool lowLong: false
    function optionsShown(card) { return ["meetingLanguage", "seriesPick"].filter(function(n) { return !!root.find(card, n); }).join("+") || "none"; }
    function answer(turn, text) {
        tc.send("test.cast", { event: { event: "answer.started", turn: turn, question: "Why?", automatic: false, provider: "fake", model: "m" } });
        tc.send("test.cast", { event: { event: "answer.delta", turn: turn, text: text } });
        tc.send("test.cast", { event: { event: "answer.done", turn: turn, provider: "fake", model: "m" } });
    }
    function atBottom(h) {   // the compact window is h tall and ends at the screen's bottom edge
        var d = overlay.compactDump();
        return d.winSize[1] === h && d.margins[1] === d.geom.y && Math.abs(d.margins[1] + h - d.screen[1]) < 1;
    }
    // #162: the Composer and the Library, found while visible and kept (find() skips hidden items).
    function keyed(it, depth) {
        if (!it || (depth || 0) > 60) return null;
        if (typeof it.fieldKey === "function") return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = keyed(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function libraryOf(it, depth) {
        if (!it || (depth || 0) > 60) return null;
        if (typeof it.capHeadings === "function") return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = libraryOf(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    property var comp: null
    property var libObj: null
    property var draftInput: null
    property var before: null
    property int waits: 0
    property bool recordingSeen: false
    function lowered(d) { return d.layer === 1 && d.focus === "none" && d.shown === true; }
    function state() { var d = overlay.compactDump(); return { geom: JSON.stringify(d.geom), library: d.library, tab: root.libObj.tab, selected: root.libObj.selectedId, draft: String(root.draftInput.text) }; }
    Client { id: tc }
    Service { id: svc; shell: shellStub }
    Overlay { id: overlay; shell: shellStub; Component.onCompleted: overlay.open("{}") }
    Timer {
        interval: 400; repeat: true; running: true
        onTriggered: {
            root.phase++;
            var card = overlay.geometryRoot(), b;
            if (root.phase === 4) {
                b = root.find(card, "copyAnswer");
                root.out.answerCopyWhileStreaming = !!b;
                root.click(b);
                root.out.answerClip = root.clip();
                root.out.answerCopied = !!b && b.text === "Copied";
            } else if (root.phase === 9) {   // 2 s later: back to Copy
                b = root.find(card, "copyAnswer");
                root.out.answerReverted = !!b && b.text === "Copy";
                root.click(root.lineButton(card, "desk-1", "rowMore"));
            } else if (root.phase === 10) {
                b = root.lineButton(card, "desk-1", "copyLine");
                root.click(b);
                root.out.lineClip = root.clip();
                root.out.lineCopied = !!b && b.text === "Copied";
            } else if (root.phase === 11) {   // the actions stay open while "Copied" shows
                b = root.lineButton(card, "desk-1", "copyLine");
                root.out.lineFeedbackVisible = !!b && b.text === "Copied";
            } else if (root.phase === 15) {   // then the actions close
                root.out.lineActionsClosed = !root.lineButton(card, "desk-1", "copyLine");
                root.click(root.lineButton(card, "desk-long", "rowMore"));
            } else if (root.phase === 16) {
                root.click(root.lineButton(card, "desk-long", "copyLine"));
            } else if (root.phase === 18) {
                root.out.shortenedClip = root.clip();
                overlay.showLibrary("restore");
            } else if (root.phase === 19) overlay.showLibrary("settings");   // the session list loads on a tab change
            else if (root.phase === 20) overlay.showLibrary("restore");
            else if (root.phase === 22) root.openNotes(card, "Fake standup");
            else if (root.phase === 25) {
                b = root.find(card, "copyNotes");
                root.click(b);
                root.out.notesClip = root.clip();
                root.out.notesCopied = !!b && b.text === "Copied";
            } else if (root.phase === 26) root.scenario("", root.ready("1", { local: false }));   // dismissed
            else if (root.phase === 30) {   // 2 s after Copy notes: back to its label
                b = root.find(card, "copyNotes");
                root.out.notesReverted = !!b && b.text === "Copy notes";
                root.scenario("copy", root.ready("1", { local: false }));
            }
            else if (root.phase === 34) {
                root.out.copyClip = root.clip();
                Quickshell.clipboardText = "Kept value";
                tc.send("test.refuse_summary", { on: true }, function() { root.scenario("copy", root.ready("1", { local: false })); });
            } else if (root.phase === 38) {
                root.out.refusedClip = root.clip();
                tc.send("test.refuse_summary", { on: false }, function() { root.scenario("", root.ready("1", { local: true })); });
            } else if (root.phase === 41) root.scenario("", root.ready("1"));   // no local flag: no Copy
            else if (root.phase === 44) {
                tc.send("test.cast", { event: { event: "notes.updated", meeting: "1", status: "ready" } });   // not final
                tc.send("test.cast", { event: root.ready("1", { status: "failed", local: false }) });
            } else if (root.phase === 47) root.scenario("open", root.ready("99", { local: false }));   // not in session.list
            else if (root.phase === 50) {
                root.out.openOutside = root.texts(root.find(card, "notesTitle")).trim();
                root.scenario("open", root.ready("1", { local: false }));   // the Library is already open
            } else if (root.phase === 53) {
                root.out.openListed = root.texts(root.find(card, "notesTitle")).trim();
                tc.send("test.action", { id: "keep" }, function() { svc.offer("Keep test", "keep", "Keep recording", 42); });
            } else if (root.phase === 54) {   // idle inhibit, with the overlay closed and no bar in this harness
                overlay.close();
                root.out.inhibitOffIdle = !svc.inhibitSurface.visible && !svc.idleInhibitor.enabled;
                tc.send("test.recording", { on: true });
            } else if (root.phase === 55) {   // #112: one Keep as one notice per boundary, even when the state is sent again
                tc.send("test.action", { id: "" }, function() {   // dismissed, so the state stays and is sent again
                    tc.send("test.split", { split: { gen: 7, title: "Design review" } }, function() { tc.send("test.recording", { on: true }); });
                });
            } else if (root.phase === 56) {
                root.out.inhibitOnRecording = svc.inhibitSurface.visible && svc.idleInhibitor.enabled && svc.idleInhibitor.window === svc.inhibitSurface && !overlay.opened;
                tc.send("test.recording", { on: false });
            } else if (root.phase === 57) {   // #112: a new boundary; Keep as one sends its gen
                tc.send("test.action", { id: "keep_together" }, function() { tc.send("test.split", { split: { gen: 8, title: "- Planning" } }); });
            } else if (root.phase === 58) {
                root.out.inhibitOffAfterStop = !svc.inhibitSurface.visible && !svc.idleInhibitor.enabled;
                root.out.summoned = root.summoned.slice();   // the compact phases summon too
                svc.compact();   // #138: the global key on a closed overlay opens it in compact
            } else if (root.phase === 59) {
                var d = overlay.compactDump(), now = root.find(card, "compactNow"), scr = Quickshell.screens[0];
                b = root.find(card, "copyAnswer");   // in the compact header
                root.click(b);
                root.out.compactOpen = { compact: d.compact, opened: d.opened, header: !!root.find(card, "compactHeader"), answer: !!now && root.texts(now).indexOf("Ship it") >= 0,
                    copied: !!b && root.clip() === "Ship it **Thursday**.", hidden: ["quick", "compactButton", "rowMore", "settings", "meetingLanguage"].filter(function(n) { return !!root.find(card, n); }) };
                root.out.compactSurface = { anchors: d.anchors, sizeIsCard: d.winSize[0] === d.geom.w && d.winSize[1] === d.geom.h, margins: d.margins[0] === d.geom.x && d.margins[1] === d.geom.y,
                    screen: d.screen[0] === scr.width && d.screen[1] === scr.height, noFocus: d.noFocus, maskIsCard: d.maskIsCard, scrim: d.scrim,
                    topRight: d.geom.y > 0 && d.geom.y < scr.height / 4 && d.geom.x > scr.width / 2 && d.geom.x + d.geom.w < scr.width };
                svc.compact();   // open: to full
            } else if (root.phase === 60) {
                var f = overlay.compactDump(), fs = Quickshell.screens[0];
                root.out.toggleFull = { compact: f.compact, anchors: f.anchors, fillsScreen: f.winSize[0] === fs.width && f.winSize[1] === fs.height, focus: !f.noFocus, scrim: f.scrim, button: !!root.find(card, "compactButton") };
                svc.compact();   // and back to compact
            } else if (root.phase === 61) {
                root.out.toggleBack = overlay.compactDump().compact;
                overlay.open('{"view":"answer"}');
                root.out.answerKeeps = overlay.compactDump().compact;
                overlay.open('{"meeting":"1"}');
            } else if (root.phase === 62) {   // the requested meeting, in the full view
                root.out.meetingFull = !overlay.compactDump().compact && overlay.compactDump().library && root.texts(root.find(card, "notesTitle")).trim() === root.out.openListed;
                overlay.setCompact(true);
                overlay.openModelPicker();
                root.out.pickerFull = !overlay.compactDump().compact;
                overlay.library = false;
                overlay.setCompact(true);
            } else if (root.phase === 63) {   // compact geometry, each release on its own: a move (-40, +40), a width (+20) and a height (+30 down), saved to compact_* only
                var before = overlay.compactDump();
                root.out.geomStart = { compact: before.compactKeys, overlay: before.overlayKeys, geom: [before.geom.x, before.geom.y, before.geom.w, before.geom.h] };
                // The card-sized window moves with the drag, so the pointer, still on the same screen spot,
                // reports window coordinates shifted by the move; the card must stay where it went.
                overlay.beginGrab(500, 500); overlay.dragTo("m", 460, 540); overlay.dragTo("m", 500, 500); overlay.endGrab();
                root.out.geomMove = overlay.compactDump().compactKeys;
                root.overlayClient(overlay).setSetting("compact_h", 200);   // a limit above the shown height
                overlay.beginGrab(500, 500); overlay.dragTo("r", 520, 500); overlay.endGrab();
                root.out.geomWide = overlay.compactDump().compactKeys;
                root.out.shownH = overlay.compactDump().geom.h;
                overlay.beginGrab(500, 500); overlay.dragTo("b", 500, 530); overlay.endGrab();
            } else if (root.phase === 64) {
                var c = overlay.compactDump();
                root.out.geomCompact = { compact: c.compactKeys, overlay: c.overlayKeys, geom: [c.geom.x, c.geom.y, c.geom.w, c.geom.h] };
                overlay.setCompact(false);
            } else if (root.phase === 65) {   // full geometry: a move (-30, -20), then a resize (+60 right)
                var fb = overlay.compactDump();
                root.out.fullStart = [fb.geom.x, fb.geom.y, fb.geom.w, fb.geom.h];
                overlay.beginGrab(500, 500); overlay.dragTo("m", 470, 480); overlay.endGrab();
                overlay.beginGrab(500, 500); overlay.dragTo("r", 560, 500); overlay.endGrab();
            } else if (root.phase === 66) {
                var g = overlay.compactDump();
                root.out.geomFull = { compact: g.compactKeys, overlay: g.overlayKeys };
                overlay.setCompact(true);
            } else if (root.phase === 67) {
                var r = overlay.compactDump(), hdr = root.find(card, "compactHeader");
                root.out.geomRestored = [r.geom.x, r.geom.y, r.geom.w, r.geom.cap];
                if (hdr) hdr.children[0].doubleClicked(null);   // the compact header's double-click resets
            } else if (root.phase === 68) {
                var z = overlay.compactDump();
                root.out.geomReset = { compact: z.compactKeys, overlay: z.overlayKeys };
                root.out.summonedAll = root.summoned.slice();
                root.briefFrom = root.summoned.length;
                // #130: the brief's notification, then Open brief (default mode, a series with history).
                root.scenario("brief", { event: "brief.ready", start: Date.now() + 300000, key: "k1" });
            } else if (root.phase === 71) {
                root.out.briefSeries = root.briefShown(card) && root.textOf(card, "briefTitle").indexOf("Weekly sync \u00b7 ") === 0
                    && root.textOf(card, "briefWith") === "With: Dev One, Dev Two" && !root.find(card, "briefNoEarlier")
                    && root.texts(root.find(card, "lastDrawer")).indexOf("Brief recap text") >= 0 && root.texts(root.find(card, "lastDrawer")).indexOf("Send the deck") >= 0
                    && !overlay.compactDump().compact;
                root.overlayClient(overlay).setSetting("meeting_mode", "interviewer");
            } else if (root.phase === 72) {
                root.out.briefInterviewer = root.briefShown(card);
                root.overlayClient(overlay).setSetting("meeting_mode", "team_meeting");
            } else if (root.phase === 73) {
                root.out.briefTeam = root.briefShown(card) && root.shownTexts(card).indexOf("Nothing captured yet") < 0;
                root.click(root.find(card, "briefClose"));
            } else if (root.phase === 74) {   // closed: the team items come back
                root.out.briefClosed = !root.find(card, "briefHeader") && root.shownTexts(root.find(card, "itemsPanel")).indexOf("Nothing captured yet") >= 0
                    && overlay.lastOpen === false;   // the brief did not open the user's Last time drawer
                // A Last time request in flight (team + series), then the brief opens: its late reply must not land.
                tc.send("test.series", { id: "s1" }, function() { overlay.open('{"view":"brief","key":"k1"}'); });
            } else if (root.phase === 76) {
                root.out.lateReplyIgnored = !!overlay.lastTime && overlay.lastTime.recap === "Brief recap text" && root.shownTexts(card).indexOf("LATE RECAP") < 0;
                tc.send("test.brief_kind", { kind: "oneoff" }, function() { overlay.open('{"view":"brief","key":"k2"}'); });
            } else if (root.phase === 77) {
                root.out.briefOneOff = root.textOf(card, "briefTitle").indexOf("Intro call") === 0 && root.textOf(card, "briefWith") === "No attendees listed" && !!root.find(card, "briefNoEarlier");
                tc.send("test.brief_kind", { kind: "nohistory" }, function() { overlay.open('{"view":"brief","key":"k3"}'); });
            } else if (root.phase === 78) {
                root.out.briefNoHistory = !!root.find(card, "briefNoEarlier") && !root.find(card, "lastDrawer") && !!root.find(card, "briefWith");
                tc.send("test.brief_kind", { kind: "stale" }, function() { overlay.open('{"view":"brief","key":"k4"}'); });
            } else if (root.phase === 79) {
                root.out.briefStale = root.textOf(card, "briefTitle") === "This meeting has changed" && !root.find(card, "briefWith");
                tc.send("test.recording", { on: true });
            } else if (root.phase === 80) {   // recording started: the brief closes; its notification now opens nothing
                root.out.recordingClosesBrief = !root.find(card, "briefHeader");
                root.briefCount = root.summoned.length;
                root.scenario("brief", { event: "brief.ready", start: Date.now() + 300000, key: "k5" });
            } else if (root.phase === 82) {
                root.out.noBriefWhileRecording = root.summoned.length === root.briefCount && !root.find(card, "briefHeader");
                root.out.summonedBrief = root.summoned.slice(root.briefFrom);
            } else if (root.phase === 83) {   // #159: compact while recording; one sample first
                overlay.open("{}");
                overlay.setCompact(true);
                root.levels([[0.9, 0.5]]);
            } else if (root.phase === 84) {   // meters found while visible and kept; the first sample sits on the right
                root.micMeter = root.find(card, "meter_mic");
                root.sysMeter = root.find(card, "meter_system");
                var mb = root.bars(root.micMeter);
                root.out.first = mb.length === 24 && mb[23] > 2 && mb.slice(0, 23).every(function(h) { return h === 2; });
                var rising = [];
                for (var i = 0; i < 29; i++) rising.push([0.1 + i * 0.8 / 28, 0.5]);
                root.levels(rising);
            } else if (root.phase === 85) {
                var m = root.bars(root.micMeter), sy = root.bars(root.sysMeter), d85 = overlay.compactDump();
                root.out.meters = { shown: !!root.find(card, "compactMeters"), bars: [m.length, sy.length],
                    micVaries: m.some(function(h) { return h !== m[0]; }),
                    sysFlat: sy.every(function(h) { return h === sy[0]; }) && sy[0] > 2,
                    frosted: Math.abs(d85.cardAlpha - 0.55) < 0.01 };
                // a long answer, so the room under the meters is measured, not the answer's length
                tc.send("test.cast", { event: { event: "answer.delta", turn: 1, text: " The rollout waits for the review, then the beta opens to the first group of users, and the dashboard tracks errors for a week before the next group joins." } });
            } else if (root.phase === 86) {   // an answer still has room for two lines under the meters
                var d86 = overlay.compactDump();
                root.out.room = !!root.find(card, "compactMeters") && d86.answerRoom / d86.answerLine >= 2;
                tc.send("test.cast", { event: { event: "state", mic: false } });
            } else if (root.phase === 87) {
                var alt = [];
                for (var j = 0; j < 24; j++) alt.push([0.8, j % 2 ? 0.7 : 0.2]);
                root.levels(alt);
            } else if (root.phase === 88) {   // You is flat and dim; Them still moves
                var mm = root.bars(root.micMeter), ss = root.bars(root.sysMeter);
                root.out.muted = mm.every(function(h) { return h === 2; }) && root.micMeter.opacity < 1
                    && ss[23] !== ss[22] && ss[23] > 2 && ss[22] > 2;
                tc.send("test.cast", { event: { event: "state", mic: true } });
            } else if (root.phase === 89) {   // Reduce motion: no history, one bar at the current level
                root.overlayClient(overlay).setSetting("reduce_motion", true);
                root.levels([[0.6, 0.3]]);
            } else if (root.phase === 90) {
                var lb = root.find(root.micMeter, "levelBar"), area = lb ? lb.parent.width : 0;
                root.out.still = root.micMeter.history.length === 0 && root.sysMeter.history.length === 0
                    && root.bars(root.micMeter).length === 0 && !!lb && Math.abs(lb.width / area - 0.6) < 0.05;
                root.overlayClient(overlay).setSetting("reduce_motion", false);
                root.levels([[0.5, 0.5], [0.4, 0.4]]);
            } else if (root.phase === 91) {   // a pause right after speech: flat with no further samples
                root.out.refilled = root.micMeter.history.length === 2;
                tc.send("test.cast", { event: { event: "state", paused: true } });
            } else if (root.phase === 92) {
                root.out.pausedFlat = root.bars(root.micMeter).every(function(h) { return h === 2; })
                    && root.bars(root.sysMeter).every(function(h) { return h === 2; }) && root.micMeter.history.length === 2;
                tc.send("test.cast", { event: { event: "state", paused: false } });
                overlay.setCompact(false);   // full view hides the meters: their history goes
            } else if (root.phase === 93) {
                overlay.setCompact(true);
            } else if (root.phase === 94) {
                root.out.reopenedClear = !!root.find(card, "compactMeters") && root.micMeter.history.length === 0 && root.sysMeter.history.length === 0;
                root.levels([[0.5, 0.5]]);
                tc.send("test.cast", { event: { event: "state", mic: false } });
                tc.send("test.recording", { on: false });   // stop while muted: both histories still clear
            } else if (root.phase === 95) {
                root.out.stopped = !root.find(card, "compactMeters") && root.micMeter.history.length === 0 && root.sysMeter.history.length === 0;
                overlay.setCompact(false);
            } else if (root.phase === 96) {
                root.out.fullAlpha = overlay.compactDump().cardAlpha === 1;
            } else if (root.phase === 97) {   // #162: closing once, with a shell whose hide() calls close() back
                overlay.open("{}");
                overlay.library = false;
                overlay.lastOpen = false;
                overlay.previewText = "";
            } else if (root.phase === 98) {   // Escape: close() calls hide() once; hide's close() returns at once
                root.base = shellStub.hides;
                overlay.escapePressed();
                root.out.closedOnce = !overlay.opened && shellStub.hides === root.base + 1;
            } else if (root.phase === 99) {   // the shell's own hide: hide, close, hide, close (returns)
                overlay.open("{}");
                root.base = shellStub.hides;
                shellStub.hide("nixarchy.meetingai");
                root.out.shellHide = !overlay.opened && shellStub.hides === root.base + 2;
            } else if (root.phase === 100) {
                overlay.open("{}");
                root.out.reopened = overlay.opened;
            } else if (root.phase === 101) {   // #162 pickers: full view, a draft typed, the Library on a meeting
                overlay.setCompact(false);
                root.comp = root.keyed(card);
                root.libObj = root.libraryOf(card);
                root.draftInput = root.find(card, "composerInput");
                if (root.draftInput) root.draftInput.text = "draft text";
                overlay.showLibrary("restore");
                root.libObj.selectById("1");
            } else if (root.phase === 102) {
                root.before = root.state();
                root.out.libraryShown = root.before.library === true;   // the state compared below includes it
                root.comp.pickerShown("attach", true);   // through the Composer's signal, as its dialog does
            } else if (root.phase === 103) {
                var d1 = overlay.compactDump();
                root.out.pickLowered = d1.layer === 1 && d1.focus === "none" && d1.shown && overlay.opened
                    && JSON.stringify(root.state()) === JSON.stringify(root.before);
                root.libObj.pickerShown("profileAttach", true);   // a second picker, through the Library's signal
                root.comp.pickerShown("attach", false);
            } else if (root.phase === 104) {
                root.out.pickStillLow = root.lowered(overlay.compactDump());
                root.libObj.pickerShown("profileAttach", false);
            } else if (root.phase === 105) {
                var d2 = overlay.compactDump();
                root.out.pickRestored = d2.layer === 3 && d2.focus === "onDemand" && d2.shown
                    && JSON.stringify(root.state()) === JSON.stringify(root.before);
                overlay.setCompact(true);
                tc.send("test.recording", { on: true });
            } else if (root.phase === 106) {   // wait until the overlay sees the recording
                var oc = root.overlayClient(overlay);
                if (!(oc && oc.recording) && root.waits++ < 5) { root.phase--; return; }
                root.recordingSeen = !!oc && oc.recording;   // never started: the recording check below fails
                overlay.pickerSeen("exportPrompt", true);   // the overlay's own dialog reports here
            } else if (root.phase === 107) {
                var oc2 = root.overlayClient(overlay);
                root.out.pickCompactRecording = root.recordingSeen && !!oc2 && oc2.recording && overlay.compactDump().compact
                    && root.lowered(overlay.compactDump());
                overlay.pickerSeen("exportPrompt", false);
                var d3 = overlay.compactDump();
                root.out.compactFocusBack = d3.focus === "none" && d3.layer === 3;   // compact's own rule
                tc.send("test.recording", { on: false });
                overlay.setCompact(false);
            } else if (root.phase === 108) {   // a summon keeps a live picker; a reopen clears a stale one
                root.comp.pickerShown("attach", true);
                overlay.open("{}");
                root.out.summonKeeps = root.lowered(overlay.compactDump());
                root.comp.pickerShown("attach", false);
                root.libObj.pickerShown("exportFolder", true);   // its close never comes
                overlay.close();
                overlay.open("{}");
                root.out.reopenClears = overlay.compactDump().layer === 3;
                root.comp.pickerShown("attach", true);
                root.libObj.pickerShown("exportFolder", false);   // late: must not raise it over attach
                root.out.lateCloseKeepsOther = root.lowered(overlay.compactDump());
                root.comp.pickerShown("attach", false);
                // #154: Draft in Gmail on a finished follow-up email, on the Now card (the Library closed).
                overlay.library = false;
                tc.send("test.gmail_ready", { on: true });
                tc.send("test.cast", { event: { event: "answer.started", turn: 77, question: "Draft a follow-up email.", automatic: false, provider: "fake", model: "m" } });
                tc.send("test.cast", { event: { event: "answer.delta", turn: 77, text: "Hi all, thanks for today." } });
            } else if (root.phase === 109) {
                root.out.draftHiddenWhileStreaming = !root.find(card, "draftGmail");
                tc.send("test.cast", { event: { event: "answer.done", turn: 77, provider: "fake", model: "m", recipe: "follow_up_email", draftable: true } });
            } else if (root.phase === 110) {
                root.out.draftShown = !!root.find(card, "draftGmail");
                tc.send("test.gmail_ready", { on: false });
            } else if (root.phase === 111) {
                root.out.draftHiddenNotReady = !root.find(card, "draftGmail");
                tc.send("test.gmail_ready", { on: true });
            } else if (root.phase === 112) {
                b = root.find(card, "draftGmail");
                root.click(b);
                root.out.draftSaving = !!b && b.text === "Saving…";
            } else if (root.phase === 113) {
                b = root.find(card, "draftGmail");
                root.out.draftResult = !!b && b.text === "Saved as a Gmail draft to 2 people";
            } else if (root.phase === 122) {   // 3 s later: back to the action
                b = root.find(card, "draftGmail");
                root.out.draftReverted = !!b && b.text === "Draft in Gmail";
                // A fresh client's now.get carries the marker too.
                tc.send("test.now", { status: "ready", question: "Draft a follow-up email.", answer: "Hi all.", turn: 77, provider: "fake", model: "m", cite_max: 0, cite_notes: 0, sources: [], suggestions: [], recipe: "follow_up_email", draftable: true });
            } else if (root.phase === 123) {
                root.libObj.client.now = { turn: -1, question: "", body: "" };
                root.libObj.client.rebuild();
            } else if (root.phase === 125) {
                root.out.draftAfterRebuild = !!root.find(card, "draftGmail");
                tc.send("test.cast", { event: { event: "answer.started", turn: 78, question: "Plain question", automatic: false, provider: "fake", model: "m" } });
                tc.send("test.cast", { event: { event: "answer.delta", turn: 78, text: "Plain answer." } });
                tc.send("test.cast", { event: { event: "answer.done", turn: 78, provider: "fake", model: "m", draftable: false } });
            } else if (root.phase === 126) {
                root.out.draftHiddenForPlain = !root.find(card, "draftGmail");
                // #187: the meeting options sit behind one button; a series error shows without it.
                root.overlayClient(overlay).setSetting("meeting_mode", "team_meeting");
            } else if (root.phase === 127) {
                root.opts = [root.optionsShown(card)];
                root.click(root.find(card, "meetingOptions"));
                root.opts.push(root.optionsShown(card));
                root.click(root.find(card, "meetingOptions"));
                root.opts.push(root.optionsShown(card));
                root.out.optionsToggle = root.opts.join(" ");
                overlay.seriesError = "series failed";
            } else if (root.phase === 128) {
                root.out.seriesErrorClosed = root.optionsShown(card) === "none" && root.shownTexts(card).indexOf("Error: series failed") >= 0;
                overlay.seriesError = "";
                // #187: compact is one row while idle, taller when pending or failed, then as tall as its answer.
                root.libObj.client.now = { turn: -1, question: "", body: "" };
                overlay.setCompact(true);
            } else if (root.phase === 129) {
                var i1 = overlay.compactDump();
                root.out.compactStrip = i1.winSize[1] === i1.strip;
                tc.send("test.cast", { event: { event: "answer.started", turn: 80, question: "Why?", automatic: false, provider: "fake", model: "m" } });
            } else if (root.phase === 130) {
                root.pendingH = overlay.compactDump().winSize[1];
                tc.send("test.cast", { event: { event: "answer.error", turn: 80, message: "no reply", provider: "fake", model: "m" } });
            } else if (root.phase === 131) {
                var i2 = overlay.compactDump();
                root.out.compactPending = root.pendingH > i2.strip && i2.winSize[1] > i2.strip && root.shownTexts(card).indexOf("no reply") >= 0;
                root.answer(81, "Short.");
            } else if (root.phase === 132) {
                root.shortH = overlay.compactDump().winSize[1];
                root.answer(82, "One line of the answer.\n\n".repeat(30));
            } else if (root.phase === 133) {
                var i3 = overlay.compactDump();
                root.longH = i3.winSize[1];
                root.out.compactGrows = root.shortH > i3.strip && root.longH > root.shortH && root.longH <= Math.ceil(i3.geom.cap);
                root.overlayClient(overlay).setSetting("compact_y", 5000);   // below the screen: clamped to its bottom edge
            } else if (root.phase === 134) {
                root.lowLong = root.atBottom(root.longH);
                root.answer(83, "Short.");
            } else if (root.phase === 135) {
                root.out.compactBottom = root.lowLong && root.atBottom(root.shortH);
                console.log("DESKTOP " + JSON.stringify(root.out));
                Qt.quit();
            }
        }
    }
}
