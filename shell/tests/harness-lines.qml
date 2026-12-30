import QtQuick
import Quickshell
import "geometry.js" as Geo

ShellRoot {
    id: root
    property int phase: 0
    property var out: ({})
    property string itemWas: ""   // #216: an item's text before the refused edit
    property var stored: []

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
    function client(it, depth) {
        if (!it || (depth || 0) > 60) return null;
        if (typeof it.openLine === "function" && it.transcript !== undefined) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = client(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function composer(it, depth) {
        if (!it || (depth || 0) > 60) return null;
        if (typeof it.addChip === "function" && typeof it.send === "function") return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = composer(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function keyed(it, depth) {   // the Composer itself: the item whose field keys tests drive (#129)
        if (!it || (depth || 0) > 60) return null;
        if (typeof it.fieldKey === "function") return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = keyed(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function visibleText(it, needle, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return "";
        if (typeof it.text === "string" && it.text.indexOf(needle) >= 0) return String(it.text);
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var s = visibleText(kids[i], needle, (depth || 0) + 1); if (s) return s; }
        return "";
    }
    function byLabel(it, needle, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        var lbl = String(it.text || it.tooltipText || it.accName || it.Accessible.name || "");
        if (it.tooltipText !== undefined && lbl.toLowerCase().indexOf(needle.toLowerCase()) >= 0) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = byLabel(kids[i], needle, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function allByLabel(it, needle, acc, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return acc;
        var lbl = String(it.text || it.tooltipText || it.accName || it.Accessible.name || "");
        if (it.tooltipText !== undefined && lbl.toLowerCase().indexOf(needle.toLowerCase()) >= 0) acc.push(it);
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) allByLabel(kids[i], needle, acc, (depth || 0) + 1);
        return acc;
    }
    property bool savedBetween: false
    // Rows of a line, stored or waiting (#242)
    function withKey(c, key) {
        const r = [];
        for (let i = 0; i < c.transcript.count; i++) if (c.lineKey(c.transcript.get(i)) === key) r.push(c.transcript.get(i));
        return r;
    }
    function waiting(id, text, short) { return { event: "transcript.final", who: "system", speaker: "Alex", speaker_key: "0", text: text, t0: 950, t1: 951, id: null, unsaved: id, edited: false, bookmarked: false, shortened: short }; }
    // Whether a line is there once, after the last line that is not later (#251)
    function inPlace(c, key) {
        const at = [];
        for (let i = 0; i < c.transcript.count; i++) if (c.lineKey(c.transcript.get(i)) === key) at.push(i);
        if (at.length !== 1) return false;
        const t0 = c.transcript.get(at[0]).t0;
        let before = at[0] - 1, after = at[0] + 1;
        while (before >= 0 && c.transcript.get(before).t0 < 0) before--;
        while (after < c.transcript.count && c.transcript.get(after).t0 < 0) after++;
        return before >= 0 && c.transcript.get(before).t0 <= t0 && after < c.transcript.count && c.transcript.get(after).t0 > t0;
    }
    function unfinished(c) { let n = 0; for (let i = 0; i < c.transcript.count; i++) if (c.transcript.get(i).partial) n++; return n; }
    function rowItem(it, lineId, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.lineId === lineId) return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = rowItem(kids[i], lineId, (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function editField(it, depth) {
        if (!it || !it.visible || (depth || 0) > 60) return null;
        if (it.objectName === "correctInput" || it.objectName === "editInput" || it.objectName === "lineInput" || it.objectName === "renameInput") return it;
        if (it.placeholderText !== undefined && it.echoMode !== undefined && it.objectName !== "composerInput" && it.objectName !== "search") return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = editField(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function press(it) {
        if (!it) return false;
        if (typeof it.clicked === "function") {
            try { it.clicked(); } catch (e) { it.clicked(null); }
            return true;
        }
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) if (press(kids[i])) return true;
        return false;
    }
    function clickInNotes(card, needle) {
        var nb = root.find(card, "notesBox") || card;
        var btn = root.byLabel(nb, needle);
        if (btn && root.press(btn)) return true;
        var walk = function(it, depth) {
            if (!it || !it.visible || (depth || 0) > 60) return null;
            if (typeof it.text === "string" && it.text.indexOf(needle) >= 0) {
                var p = it;
                while (p && p !== nb) {
                    if (typeof p.clicked === "function") return p;
                    var ks = p.children || [];
                    for (var j = 0; j < ks.length; j++) if (ks[j].visible && typeof ks[j].clicked === "function") return ks[j];
                    p = p.parent;
                }
            }
            var kids = it.children || [];
            for (var i = 0; i < kids.length; i++) { var f = walk(kids[i], (depth || 0) + 1); if (f) return f; }
            return null;
        };
        return root.press(walk(nb, 0));
    }
    function libOf(it, depth) {   // the Library item (#151)
        if (!it || (depth || 0) > 60) return null;
        if (typeof it.startEdit === "function") return it;
        var kids = it.children || [];
        for (var i = 0; i < kids.length; i++) { var f = root.libOf(kids[i], (depth || 0) + 1); if (f) return f; }
        return null;
    }
    function settingInput(it, label) {   // a settings field, by its accessible name (#216)
        return root.findAll(it, "settingField", []).find(function(f) { return f.accessibleName === label; }) || null;
    }
    function findRow(c, id) {
        for (var i = 0; c && i < c.transcript.count; i++) if (c.transcript.get(i).lineId === id) return c.transcript.get(i);
        return null;
    }

    Overlay { id: overlay; Component.onCompleted: overlay.open("{}") }

    Timer {
        interval: 500; repeat: true; running: true
        onTriggered: {
            root.phase++;
            var card = overlay.geometryRoot(), c = root.client(overlay), comp = root.composer(overlay);
            var r1, rs, more, corr, bm, askBtn, fld, noteBtn, regBtn;
            if (root.phase === 2) {
                overlay.showLibrary("settings");   // load session.list on tab change
            } else if (root.phase === 3) {
                overlay.showLibrary("restore");
                noteBtn = root.find(card, "openNotes");
                if (noteBtn) root.press(noteBtn);
            } else if (root.phase === 4) {
                // Before any edit, notes are not stale and Regenerate is hidden
                regBtn = root.find(card, "regenerateNotes") || root.find(card, "regenerate") || root.byLabel(card, "Regenerate");
                root.out.regenerateHiddenWhenFresh = !regBtn && !root.find(card, "notesStale");
                overlay.library = false;
            } else if (root.phase === 5) {
                // Shortened live row hides Correct; line-1 opens its "⋯" menu
                rs = root.rowItem(card, "live-short");
                if (rs) {
                    more = root.find(rs, "lineMore") || root.find(rs, "rowMore") || root.byLabel(rs, "⋯") || root.byLabel(rs, "more");
                    if (more) root.press(more);
                    corr = root.find(rs, "correctLine") || root.find(rs, "correct") || root.byLabel(rs, "Correct");
                    root.out.shortenedHidesCorrect = !corr;
                }
                r1 = root.rowItem(card, "line-1");
                more = r1 ? (root.find(r1, "lineMore") || root.find(r1, "rowMore") || root.byLabel(r1, "⋯") || root.byLabel(r1, "more")) : null;
                if (more) root.press(more);
            } else if (root.phase === 6) {
                r1 = root.rowItem(card, "line-1");
                Geo.dump(card, overlay.ctl, "lines-menu", overlay.winW, overlay.winH);
                corr = r1 ? (root.find(r1, "correctLine") || root.find(r1, "correct") || root.byLabel(r1, "Correct")) : null;
                if (corr) root.press(corr);
                fld = r1 ? root.editField(r1, 0) : root.editField(card, 0);
                if (fld) { fld.text = "Corrected Kafka lag"; fld.accepted(); }
            } else if (root.phase === 7) {
                var m1 = root.findRow(c, "line-1");
                r1 = root.rowItem(card, "line-1");
                root.out.correctedText = (!!m1 && m1.body === "Corrected Kafka lag") && root.visibleText(card, "Corrected Kafka lag") !== "";
                root.out.editedMark = (!!m1 && m1.edited === true && m1.heard === "Misheard Kafka lag") || !!root.find(card, "editedMark") || root.visibleText(card, "edited") !== "";
                root.out.changedAfter = (!!c && (c.now.changedAfter === true || c.now.renamedAfter === true)) || !!root.find(card, "nowChangedAfter") || !!root.find(card, "nowNamesChanged") || root.visibleText(card, "changed after") !== "";
                // Bookmark line-1
                more = r1 ? (root.find(r1, "lineMore") || root.find(r1, "rowMore") || root.byLabel(r1, "⋯") || root.byLabel(r1, "more")) : null;
                if (more && !(root.find(r1, "bookmarkLine") || root.find(r1, "bookmark") || root.byLabel(r1, "Bookmark"))) root.press(more);
                bm = r1 ? (root.find(r1, "bookmarkLine") || root.find(r1, "bookmark") || root.byLabel(r1, "Bookmark")) : null;
                if (bm) root.press(bm);
            } else if (root.phase === 8) {
                var mb = root.findRow(c, "line-1");
                root.out.bookmarkedBefore = (!!mb && mb.bookmarked === true) || root.visibleText(card, "\u2605") !== "";
                if (c) c.rebuild();
            } else if (root.phase === 9) {
                var ma = root.findRow(c, "line-1");
                root.out.bookmarkReloaded = (!!ma && ma.bookmarked === true) && (root.visibleText(card, "\u2605") !== "" || !!root.find(card, "bookmarkStar") || !!root.find(card, "bookmarkedMark"));
                // Ask about line-1 with empty input -> sends default text and line-1
                r1 = root.rowItem(card, "line-1");
                more = r1 ? (root.find(r1, "lineMore") || root.find(r1, "rowMore") || root.byLabel(r1, "⋯") || root.byLabel(r1, "more")) : null;
                if (more && !(root.find(r1, "askLine") || root.find(r1, "ask") || root.byLabel(r1, "Ask"))) root.press(more);
                askBtn = r1 ? (root.find(r1, "askLine") || root.find(r1, "ask") || root.byLabel(r1, "Ask")) : null;
                if (askBtn) root.press(askBtn);
                root.out.quoteShown = (!!c && !!c.quote && c.quote.line === "line-1") || !!root.find(card, "quoteChip");
                var ci = root.find(card, "composerInput");
                if (ci) ci.text = "";
                if (comp) comp.send();
            } else if (root.phase === 11) {
                root.out.quoteCleared = !c || !c.quote || !c.quote.line;
                // typed text is never an app request; the button is, and so is its retry
                overlay.submit("typed q", []);
                overlay.quick();
                if (c) c.retry();
                // Open Library -> Restore -> select Fake standup ("1"): notes are now stale after the edit
                overlay.showLibrary("restore");
                noteBtn = root.find(card, "openNotes");
                if (noteBtn) root.press(noteBtn);
            } else if (root.phase === 12) {
                Geo.dump(card, overlay.ctl, "meeting-view", overlay.winW, overlay.winH);
                var staleCap = root.find(card, "notesStale");
                regBtn = root.find(card, "regenerateNotes") || root.find(card, "regenerate") || root.byLabel(card, "Regenerate");
                root.out.staleShown = !!staleCap && String(staleCap.text).indexOf("These notes may be out of date") >= 0;
                root.out.regenerateShownWhenStale = !!regBtn;
                root.out.timelineShown = root.visibleText(card, "Discussed the rollout window.") !== "";
                root.out.itemsShown = root.visibleText(card, "Pad the migration by two days") !== "";
                root.out.bookmarksShown = root.visibleText(card, "Past bookmark moment") !== "";
                var minorTg = root.find(card, "minorToggle");   // a minor action sits behind "Mentioned (1)" until it is pressed (Return/Space call the same clicked())
                root.out.minorCollapsed = !!minorTg && String(minorTg.Accessible.name) === "Mentioned (1)" && root.visibleText(card, "Look at the dashboard colours") === "";
                if (minorTg) { minorTg.forceActiveFocus(Qt.TabFocusReason); root.out.minorFocused = minorTg.activeFocus; root.press(minorTg); }
                if (regBtn) root.press(regBtn);
            } else if (root.phase === 13) {
                root.out.minorShown = root.visibleText(card, "Look at the dashboard colours") !== "";
                root.out.pendingKeepsNotes = root.visibleText(card, "Writing notes") !== "" &&
                    root.visibleText(card, "Initial notes") !== "" && !root.find(card, "regenerateNotes");
                if (c) c.send("test.recap_failed", { meeting: "1" });
            } else if (root.phase === 14) {
                regBtn = root.find(card, "regenerateNotes");
                root.out.failureKeepsNotes = root.visibleText(card, "HTTP 503") !== "" &&
                    root.visibleText(card, "Initial notes") !== "" && !!root.find(card, "notesStale");
                root.out.retryShown = !!regBtn && regBtn.text === "Retry";
                if (regBtn) root.press(regBtn);
            } else if (root.phase === 15) {
                regBtn = root.find(card, "regenerateNotes") || root.find(card, "regenerate") || root.byLabel(card, "Regenerate");
                root.out.regenerated = !root.find(card, "notesStale") && !regBtn && root.visibleText(card, "Regenerated notes") !== "";
                // Click timeline link (1:00–3:00 -> past-chunk)
                if (!root.press(root.find(card, "chunkLink0") || root.find(card, "timelineLink0") || root.find(card, "chunk0"))) {
                    root.clickInNotes(card, "1:00");
                }
            } else if (root.phase === 16) {
                var rc = root.findRow(c, "past-chunk");
                root.out.chunkJump = !!c && c.currentMeeting === "1" && !!rc && rc.flash === true;
                // Back to m1 so the next link also tests restoring meeting "1"
                if (c) c.send("session.restore", { id: "m1" });
                overlay.showLibrary("restore");
                noteBtn = root.find(card, "openNotes");
                if (noteBtn) root.press(noteBtn);
            } else if (root.phase === 17) {
                // Click item link (2:05 -> past-item)
                if (!root.press(root.find(card, "itemLink0") || root.find(card, "meetingItem0") || root.find(card, "item0"))) {
                    root.clickInNotes(card, "2:05");
                }
            } else if (root.phase === 18) {
                var ri = root.findRow(c, "past-item");
                root.out.itemJump = !!c && c.currentMeeting === "1" && !!ri && ri.flash === true;
                if (c) c.send("session.restore", { id: "m1" });
                overlay.showLibrary("restore");
                noteBtn = root.find(card, "openNotes");
                if (noteBtn) root.press(noteBtn);
            } else if (root.phase === 19) {
                // Click bookmark link (4:00 -> past-bmark)
                if (!root.press(root.find(card, "bookmarkLink0") || root.find(card, "bookmark0"))) {
                    if (!root.clickInNotes(card, "4:00")) root.clickInNotes(card, "Past bookmark moment");
                }
            } else if (root.phase === 20) {
                var rb = root.findRow(c, "past-bmark");
                root.out.bookmarkJump = !!c && c.currentMeeting === "1" && !!rb && rb.flash === true;
                // Restored answer from history shows Based on chips with [1] stripped
                var ans = null;
                for (var k = 0; c && k < c.transcript.count; k++) if (c.transcript.get(k).who === "answer") ans = c.transcript.get(k);
                var ansText = root.visibleText(card, "See the rollout window");
                var chip = root.find(card, "sourceChip0");
                root.out.restoredChips = !!ans && !!root.find(card, "answerSources") && !!chip && String(chip.text) === "1:00 \u00b7 Alex" && ansText !== "" && ansText.indexOf("[1]") < 0;
                // Also test Open transcript button in meeting view
                if (c) c.send("session.restore", { id: "m1" });
                overlay.showLibrary("restore");
                noteBtn = root.find(card, "openNotes");
                if (noteBtn) root.press(noteBtn);
            } else if (root.phase === 21) {
                var openTr = root.find(card, "openTranscript") || root.byLabel(card, "Open transcript");
                root.out.hasOpenTranscript = !!openTr;
                if (openTr) root.press(openTr);
            } else if (root.phase === 22) {
                root.out.openedTranscript = !!c && c.currentMeeting === "1";
                if (c) c.send("test.recap_interrupted", { meeting: "1" });
                overlay.showLibrary("restore");
                noteBtn = root.find(card, "openNotes");
                if (noteBtn) root.press(noteBtn);
            } else if (root.phase === 23) {
                regBtn = root.find(card, "regenerateNotes");
                root.out.interruptedKeepsNotes = root.visibleText(card, "Recording was interrupted") !== "" &&
                    root.visibleText(card, "Notes generation was interrupted") !== "" &&
                    root.visibleText(card, "Regenerated notes") !== "" &&
                    !!regBtn && regBtn.text === "Retry";
                overlay.library = false;
            } else if (root.phase === 24) {   // typed notes (#128): "-" lines are notes unless something is attached
                var ti = root.find(card, "composerInput");
                ti.text = "- ship it"; comp.send();
                ti.text = "-"; comp.send();
                root.out.dashAloneKept = ti.text === "-";
                c.quote = { line: "line-1", label: "line one" };
                ti.text = "- with quote"; comp.send();
                comp.addChip({ kind: "text", label: "Pasted", text: "chip body" });
                ti.text = "- with chip"; comp.send();
            } else if (root.phase === 25) {
                var cap = root.find(card, "noteCaption");
                root.out.noteCaption = !!cap && cap.visible && String(cap.text) === "Noted \u00b7 0:42";
                var tl = root.find(card, "composerInput");
                tl.text = "- " + "x".repeat(501); comp.send();
            } else if (root.phase === 26) {   // a rejected note comes back to fix, with the error
                var tr = root.find(card, "composerInput"), ec = root.find(card, "noteCaption");
                root.out.rejectedNoteKept = tr.text === "- " + "x".repeat(501) && !!ec && String(ec.text).indexOf("Error:") === 0;
                tr.text = "";
                if (c) c.send("test.recap_ready", { meeting: "1" });
                overlay.showLibrary("restore");
                noteBtn = root.find(card, "openNotes");
                if (noteBtn) root.press(noteBtn);
            } else if (root.phase === 27) {
                var add = root.find(card, "typedAdd");
                root.out.typedSection = !!root.find(card, "typedNotes") && !!add;
                root.out.regenerateHiddenBeforeTyped = !root.find(card, "regenerateNotes");
                if (add) { add.text = "added later"; add.accepted(); }
            } else if (root.phase === 28) {
                root.out.typedListed = root.visibleText(card, "after \u00b7 added later") !== "";
                var rg = root.find(card, "regenerateNotes");
                root.out.regenerateAfterTyped = !!rg && rg.text === "Regenerate";
                root.press(root.find(card, "typedEditButton0"));
            } else if (root.phase === 29) {
                var te = root.find(card, "typedEdit0");
                root.out.typedEditOpen = !!te;
                if (te) { te.text = "edited later"; te.accepted(); }
            } else if (root.phase === 30) {
                root.out.typedEdited = root.visibleText(card, "edited later") !== "";
                root.press(root.find(card, "typedDelete0"));
            } else if (root.phase === 31) {
                root.out.typedDeleted = root.visibleText(card, "edited later") === "";
                overlay.library = false;
            } else if (root.phase === 32) {   // the "/" picker (#129), driven through the field's key handler
                var pi = root.find(card, "composerInput");
                pi.text = "/";
                var e0 = root.find(card, "pickEntry0"), e1 = root.find(card, "pickEntry1");
                root.out.pickerListsRecipes = !!e0 && e0.text === "Follow-up email" && !!e1 && e1.text === "Status update" && !root.find(card, "pickEntry2");
                pi.text = "";
                if (c) c.send("test.recipes_recording", { on: true });
            } else if (root.phase === 33) {
                var pk = root.find(card, "composerInput");
                pk.text = "/";
                var first = root.find(card, "pickEntry0");
                root.out.catchUpWhileRecording = !!first && first.text === "Catch me up";
                pk.text = "/stat";
                var only = root.find(card, "pickEntry0");
                root.out.pickerFilters = !!only && only.text === "Status update" && !root.find(card, "pickEntry1");
                var enter = { key: Qt.Key_Return, modifiers: 0, accepted: false };
                root.keyed(card).fieldKey(enter);
                root.out.enterRunsRecipe = enter.accepted && pk.text === "";
                pk.text = "/";
                var down = { key: Qt.Key_Down, modifiers: 0, accepted: false };
                root.keyed(card).fieldKey(down);
                var enter2 = { key: Qt.Key_Return, modifiers: 0, accepted: false };
                root.keyed(card).fieldKey(enter2);   // Catch me up, then Down: Follow-up email
                root.out.arrowsMove = down.accepted && enter2.accepted;
                pk.text = "/catch";
                root.keyed(card).fieldKey({ key: Qt.Key_Enter, modifiers: 0, accepted: false });
            } else if (root.phase === 34) {
                var pe = root.find(card, "composerInput");
                pe.text = "/stat";
                var esc = { key: Qt.Key_Escape, modifiers: 0, accepted: false };
                root.keyed(card).fieldKey(esc);
                root.out.escapeKeepsText = esc.accepted && pe.text === "/stat" && !root.find(card, "pickEntry0") && overlay.opened;
                pe.text = ""; pe.text = "/stat";
                var shift = { key: Qt.Key_Return, modifiers: Qt.ShiftModifier, accepted: false };
                root.keyed(card).fieldKey(shift);
                root.out.shiftEnterUnchanged = !shift.accepted && pe.text === "/stat";
                pe.text = "/foll";
                var click = root.find(card, "pickEntry0");
                if (click) root.press(click);
                root.out.clickRuns = !!click && pe.text === "";
                pe.text = "/zzz not a recipe";
                root.out.unmatchedHidesList = !root.find(card, "pickEntry0");
                root.keyed(card).fieldKey({ key: Qt.Key_Return, modifiers: 0, accepted: false });
                root.keyed(card).addChip({ kind: "text", label: "Pasted", text: "chip body" });
                pe.text = "/";
                root.out.attachmentHidesList = !root.find(card, "pickEntry0");
                root.keyed(card).chips = [];
                pe.text = "";
                var one = { key: Qt.Key_1, modifiers: 0, accepted: false };
                const had = c.suggestions;
                c.suggestions = [];
                root.keyed(card).fieldKey(one);
                const typed = !one.accepted;   // nothing to pick: the digit is typed (#253)
                c.suggestions = ["Fake suggestion"];
                root.keyed(card).fieldKey(one);
                c.suggestions = had;
                root.out.digitStillPicks = typed && one.accepted;
                pe.text = "- noted by key";
                root.keyed(card).fieldKey({ key: Qt.Key_Return, modifiers: 0, accepted: false });
                if (c) c.send("test.recipes_reconnect", {});
            } else if (root.phase === 37) {   // reconnected: the list was loaded again
                var pr = root.find(card, "composerInput");
                pr.text = "/added";
                var added = root.find(card, "pickEntry0");
                root.out.reconnectRefreshed = !!added && added.text === "Added elsewhere";
                pr.text = "";
                overlay.showMeeting("3");   // another meeting, while recording
            } else if (root.phase === 38) {
                var other = root.find(card, "meetingRecipes");
                root.out.recipesDisabledForOther = !!other && other.visible && !other.enabled;
                overlay.showMeeting("1");   // the meeting being recorded
            } else if (root.phase === 39) {
                var cur = root.find(card, "meetingRecipes");
                root.out.recipesEnabledForCurrent = !!cur && cur.enabled;
                if (cur) root.press(cur);
                var su = root.find(card, "meetingRecipe1");
                if (su) root.press(su);
                root.out.currentRunsAndCloses = !!su && !overlay.library;
                if (c) c.send("test.recipes_recording", { on: false });
            } else if (root.phase === 40) {
                // The answer arrives like an ask's: NOW shows the recipe's prompt as the question (#129).
                root.out.currentAnswerShown = !!c && String(c.now.question) === "Write a status update." && root.visibleText(card, "Write a status update.") !== "";
                overlay.showMeeting("3");
            } else if (root.phase === 41) {
                var rb3 = root.find(card, "meetingRecipes");
                if (rb3) root.press(rb3);
                var fe = root.find(card, "meetingRecipe0");
                root.out.otherMeetingMenu = !!fe && fe.text === "Follow-up email";
                if (fe) root.press(fe);
            } else if (root.phase === 42) {
                root.out.otherRunsAndCloses = !overlay.library;
                root.out.otherAnswerShown = !!c && String(c.now.question) === "Draft a follow-up email.";
                overlay.showLibrary("restore");
                var libRoot = root.find(card, "meetingRecipes");
                // A refused restore runs nothing: call the page's own path with a meeting the fake refuses.
                var lib = libRoot ? libRoot : null;
                while (lib && typeof lib.runRecipeOn !== "function") lib = lib.parent;
                if (lib) lib.runRecipeOn("refused", { id: 2, name: "Status update" });
            } else if (root.phase === 43) {   // after the refusal's reply: still in the Library, with the error
                root.out.refusedStaysOpen = overlay.library && root.visibleText(card, "Stop recording first.") !== "";
                overlay.showLibrary("prompts");
            } else if (root.phase === 44) {
                var sec = root.find(card, "recipesSection");
                if (sec) root.press(sec);
                var i0 = root.find(card, "recipeItem0");
                root.out.recipesListed = !!i0 && i0.text === "Follow-up email";
                root.press(root.find(card, "recipeNew"));
                root.find(card, "recipeName").text = "Risks";
                root.find(card, "recipePrompt").text = "List the risks.";
                root.press(root.find(card, "recipeSave"));
            } else if (root.phase === 45) {
                root.out.recipeSaved = root.visibleText(card, "Risks") !== "";
                root.press(root.find(card, "recipeItem0"));
                root.out.recipeEditorFills = root.find(card, "recipeName").text === "Follow-up email";
                root.press(root.find(card, "recipeDelete"));
                var kept = root.find(card, "recipeItem0");
                root.out.recipeDeleteAsks = !!root.find(card, "confirmOk") && !!kept && kept.text === "Follow-up email";
                root.press(root.find(card, "confirmCancel"));
                root.press(root.find(card, "recipeDelete"));
                root.press(root.find(card, "confirmOk"));
            } else if (root.phase === 46) {
                var d0 = root.find(card, "recipeItem0");
                root.out.recipeDeleted = !!d0 && d0.text === "Status update";
                root.press(root.find(card, "recipesReset"));
                root.out.recipesResetAsks = !!root.find(card, "confirmOk");
                root.press(root.find(card, "confirmCancel"));
                root.press(root.find(card, "recipesReset"));
                root.press(root.find(card, "confirmOk"));
            } else if (root.phase === 47) {
                var names = [0, 1, 2, 3].map(function(i) { var it = root.find(card, "recipeItem" + i); return it ? String(it.text) : ""; });
                root.out.recipesRestored = names.join("|") === "Follow-up email|Status update|Added elsewhere|Risks";
                if (c) c.askCommand("recipes.run", { id: 1, meeting: "cancel" }, "Follow-up email");   // cancelled before it starts
            } else if (root.phase === 48) {
                root.out.cancelStopsWaiting = !!c && !c.answering && !c.awaitingStart;
                if (c) c.send("test.recap_ready", { meeting: "3" });   // earlier phases left the notes failed
                overlay.showMeeting("3");   // #151: edit a finished meeting's notes
            } else if (root.phase === 50) {
                var lib151 = root.libOf(card);
                root.press(root.find(card, "editNotes"));
                var ed = root.find(card, "notesEditor");
                root.out.editorShowsMarkdown = !!ed && !!lib151 && ed.text === lib151.notes && ed.text.indexOf("## ") === 0;
                root.press(root.find(card, "cancelNotes"));   // unchanged: closes without asking
                root.out.cleanCancelNoAsk = !root.find(card, "confirmOk") && !root.find(card, "notesEditor");
            } else if (root.phase === 51) {
                root.press(root.find(card, "editNotes"));
                var ed2 = root.find(card, "notesEditor");
                if (ed2) ed2.text = ed2.text + "\nOwner fix";
                if (ed2) { ed2.forceActiveFocus(); ed2.Keys.escapePressed(null); }   // the editor's own Escape binding asks too
                root.out.escapeAsks = !!root.find(card, "confirmOk");
                root.press(root.find(card, "confirmCancel"));
                root.press(root.find(card, "cancelNotes"));
                root.out.dirtyCancelAsks = !!root.find(card, "confirmOk");
                root.press(root.find(card, "confirmCancel"));   // decline: the draft stays
            } else if (root.phase === 52) {
                var ed3 = root.find(card, "notesEditor");
                root.out.declineKeepsDraft = !!ed3 && ed3.text.indexOf("Owner fix") >= 0;
                var lib2 = root.libOf(card);
                if (lib2) lib2.selectById("1");   // switching meetings with a changed draft asks
                root.out.switchAsks = !!root.find(card, "confirmOk") && !!lib2 && lib2.editingMeeting === "3" && lib2.selectedId === "3";
                root.press(root.find(card, "confirmCancel"));
            } else if (root.phase === 53) {
                root.press(root.find(card, "saveNotes"));
            } else if (root.phase === 55) {
                root.out.editedMarkShown = !!root.find(card, "notesEditedMark") && !root.find(card, "notesEditor");
                root.out.regenerateShownWhenEdited = !!root.find(card, "regenerateNotes");
                root.out.revertShown = !!root.find(card, "revertNotes");
                root.press(root.find(card, "regenerateNotes"));
                root.out.regenerateAsks = !!root.find(card, "confirmOk");
                root.press(root.find(card, "confirmCancel"));   // declined: nothing is sent
            } else if (root.phase === 56) {
                root.press(root.find(card, "regenerateNotes"));
                var lib56 = root.libOf(card);
                if (lib56) lib56.selectedId = "1";   // the selection moves while the dialog is open
                root.press(root.find(card, "confirmOk"));
                if (lib56) lib56.selectedId = "3";
            } else if (root.phase === 58) {
                root.out.undoShown = !!root.find(card, "undoNotes");
                root.press(root.find(card, "undoNotes"));
            } else if (root.phase === 60) {
                root.out.undoRestored = root.visibleText(card, "Owner fix") !== "" && !!root.find(card, "notesEditedMark");
                // #131: kept audio, by an online engine.
                if (c) c.send("test.audio", { meeting: "3", audio: { kept: true, complete: true, engine: "Deepgram", engine_local: false, expires_at: 1900000000 } });
            } else if (root.phase === 62) {
                root.out.retranscribeShown = !!root.find(card, "retranscribe") && !!root.find(card, "deleteAudio");
                root.press(root.find(card, "retranscribe"));
                root.out.retranscribeWarns = !!root.find(card, "confirmOk") && root.visibleText(card, "The audio is sent to Deepgram.") !== "" && root.visibleText(card, "transcript edits are lost") !== "";
                root.press(root.find(card, "confirmOk"));
            } else if (root.phase === 64) {
                root.out.progressShown = root.visibleText(card, "Transcribing again: 1 of 2 minutes") !== "";
                if (c) c.send("test.retranscribe_done", { meeting: "3" });
            } else if (root.phase === 66) {
                root.out.doneShown = root.visibleText(card, "the notes could not be regenerated") !== "";
                root.press(root.find(card, "deleteAudio"));
                root.out.deleteAudioAsks = !!root.find(card, "confirmOk");
                root.press(root.find(card, "confirmOk"));
            } else if (root.phase === 68) {
                root.out.audioDeleted = !root.find(card, "deleteAudio") && !root.find(card, "retranscribe");
                if (c) c.send("test.audio", { meeting: "3", audio: { kept: true, complete: false } });
            } else if (root.phase === 70) {
                root.out.incompleteNote = root.visibleText(card, "Audio was not kept for the whole meeting") !== "" && !root.find(card, "retranscribe") && !!root.find(card, "deleteAudio");
                if (c) c.send("test.audio", { meeting: "3", audio: { kept: true, complete: true }, split: true });   // #112
                if (c) c.send("test.audio_chip", { on: true });
            } else if (root.phase === 72) {
                root.out.audioChip = !!root.find(card, "audioKept");
                root.out.splitShown = root.visibleText(card, "Split from a longer recording") !== "" && !root.find(card, "retranscribe") && !!root.find(card, "deleteAudio");
                if (c) c.send("test.audio_chip", { on: false });
                if (c) c.setSetting("keep_audio", true);
                overlay.showLibrary("settings");
            } else if (root.phase === 74) {
                var keep = root.find(card, "keepAudioToggle");
                root.out.keepAudioOn = !!keep && keep.checked === true;
                if (keep) keep.toggled();   // turning it off asks: it deletes all kept audio
                root.out.keepOffAsks = !!root.find(card, "confirmOk") && root.visibleText(card, "delete all audio kept so far") !== "";
                root.press(root.find(card, "confirmCancel"));
            } else if (root.phase === 76) {
                var keep2 = root.find(card, "keepAudioToggle");
                root.out.cancelKeepsOn = !!keep2 && keep2.checked === true;
                if (keep2) keep2.toggled();
                root.press(root.find(card, "confirmOk"));
            } else if (root.phase === 78) {
                var keep3 = root.find(card, "keepAudioToggle");
                root.out.confirmTurnsOff = !!keep3 && keep3.checked === false;
                root.out.researchListed = root.visibleText(card, "Research tools (Claude Code only)") !== "";   // #180
                overlay.showLibrary("profiles");
            } else if (root.phase === 80) {
                var state = root.find(card, "projectFolderState");
                root.out.folderShown = !!state && state.text.indexOf("412 files indexed") >= 0 && !!root.find(card, "chooseProjectFolder");
                root.press(root.find(card, "clearProjectFolder"));
            } else if (root.phase === 82) {
                var cleared = root.find(card, "projectFolderState");
                // find() skips hidden items: Clear is gone once there is no folder.
                root.out.folderCleared = !!cleared && cleared.text === "No folder" && !root.find(card, "clearProjectFolder");
                // #199: transcribed again while open. Old lines go, chat rows and the answer stay.
                var ids = function() { var r = []; for (var i = 0; i < c.transcript.count; i++) r.push(c.transcript.get(i).who + ":" + c.transcript.get(i).body); return r.join("|"); };
                var said = function(id, text) { return { event: "transcript.final", who: "system", speaker: "Them", text: text, t0: 1, t1: 2, id: id }; };
                c.onEvent({ event: "session.reset" });
                c.state = Object.assign({}, c.state, { meeting: "1" });
                c.onEvent(said("old-1", "old one"));
                c.onEvent({ event: "history", rows: [{ who: "question", text: "asked before" }, { who: "answer", text: "answered before" }] });
                c.onEvent(said("old-2", "old two"));
                c.onEvent(said(undefined, "never saved"));
                c.onEvent({ event: "transcript.partial", who: "system", text: "half a" });
                c.now = Object.assign({}, c.now, { turn: 7, body: "still here" });
                c.quote = { line: "old-2", label: "old two" };
                c.onEvent({ event: "transcript.replaced", meeting: "2" });
                root.out.otherMeetingKept = ids().indexOf("old two") >= 0 && c.quote !== null;
                c.openLine("not-loaded");   // its reply comes after the replacement
                c.rebuild();
                c.onEvent({ event: "transcript.replaced", meeting: "1" });
                ["new one", "new two", "new three"].forEach(function(t, n) { c.onEvent(said("new-" + n, t)); });
                root.out.replacedRows = ids();
                root.out.replacedKeepsNow = c.now.body === "still here" && c.now.changedAfter === true && c.quote === null;
            } else if (root.phase === 83) {
                var late = [];
                for (var li = 0; li < c.transcript.count; li++) late.push(c.transcript.get(li).body);
                root.out.lateReplyIgnored = late.join("|") === "asked before|answered before|new one|new two|new three" && !c.viewingPast;
                // A split moves the open session to its last part (#203): state first, then its lines.
                c.onEvent({ event: "state", meeting: "part-2" });
                c.onEvent({ event: "transcript.replaced", meeting: "part-2" });
                c.onEvent({ event: "transcript.final", who: "system", speaker: "", speaker_key: "", text: "last part", t0: 1, t1: 2, id: "part-1", edited: false, bookmarked: false });
                var part = [];
                for (var pi = 0; pi < c.transcript.count; pi++) part.push(c.transcript.get(pi).body);
                root.out.splitShowsLastPart = part.join("|") === "asked before|answered before|last part";
                c.onEvent({ event: "state", meeting: "1" });
                c.ask("cancel me");
                c.send("test.status_race", {});
                overlay.showLibrary("providers");
                root.libOf(card).load();   // asks again before the first reply
            } else if (root.phase === 85) {
                root.out.askCancelStopsWaiting = !c.answering && !c.awaitingStart;
                var race = root.libOf(card).status["race"];
                root.out.libraryStatusLatest = !!race && race.state === "newer";
                c.send("test.status_race", {});
                c.settings = Object.assign({}, c.settings, { chat_provider: "nope" });   // its model list fails, so the status is asked for
                overlay.loadModelList(false, false);
            } else if (root.phase === 87) {
                root.out.overlayStatusLatest = !!overlay.pstatus["race"] && overlay.pstatus["race"].state === "newer";
                overlay.showLibrary("settings");
                c.setSetting("voice_commands", true);   // #216: refused, there is no enrolled voice
            } else if (root.phase === 88) {
                root.out.refusedSettingBack = c.settings.voice_commands !== true && root.libOf(card).error !== "";
                const hours = root.settingInput(card, "Audio keep hours"), apps = root.settingInput(card, "Capture exclude apps");
                if (hours && apps) {
                    hours.forceActiveFocus();
                    hours.text = "500";
                    apps.forceActiveFocus();
                    root.out.settingFocusMoved = apps.activeFocus;
                }
            } else if (root.phase === 89) {
                const hours = root.settingInput(card, "Audio keep hours"), apps = root.settingInput(card, "Capture exclude apps");
                root.out.refusedFieldBack = !!hours && hours.text === "24" && root.libOf(card).error.indexOf("500") >= 0;
                if (apps) apps.focus = false;
            } else if (root.phase === 90) {
                root.out.unchangedFieldKeepsError = root.libOf(card).error.indexOf("500") >= 0;
                overlay.library = false;
                c.onEvent({ event: "state", meeting: "1" });   // the meeting with items
                overlay.itemsOpen = true;
            } else if (root.phase === 91) {
                const item = root.find(card, "itemText");
                if (item) {
                    root.itemWas = item.text;
                    item.forceActiveFocus();
                    item.text = "[refuse] typed item";
                    item.Keys.returnPressed(null);
                }
            } else if (root.phase === 92) {
                const item = root.find(card, "itemText");
                const said = [];
                for (let i = 0; i < c.transcript.count; i++) if (c.transcript.get(i).who === "error") said.push(c.transcript.get(i).body);
                root.out.refusedItemBack = !!item && root.itemWas !== "" && item.text === root.itemWas && said.length > 0 && said[said.length - 1].indexOf("[refuse] typed item") >= 0;
                c.ask("still waiting");
                c.askReply(c.askSeq - 1)({ ok: false, error: "the older one failed" });
                const last = c.transcript.get(c.transcript.count - 1);
                root.out.olderFailureApart = c.answering && c.awaitingStart && c.now.error === "" && last.who === "error" && last.body === "the older one failed";
                c.refused({ ok: false, error: "no" }, "typed note");
                root.out.refusalKeepsAnswering = c.answering && c.awaitingStart && c.transcript.get(c.transcript.count - 1).body.indexOf("typed note") >= 0;
                c.askReply(c.askSeq)({ ok: false, error: "this one failed" });
                root.out.ownFailureInNow = c.now.error === "this one failed" && !c.answering;
                c.send("session.restore", { id: "1" });   // three stored lines
            } else if (root.phase === 94) {
                c.pageLines = 2;
                c.rebuild();
                c.onEvent({ event: "transcript.final", who: "system", speaker: "Dana", text: "said before the first page", t0: 890, t1: 891, id: "line-early" });
                // Answered between the first and the second page: a line that is stored already, and one that is not yet.
                c.send("transcript.get", { after_line: 0 }, function(r) {
                    root.stored = r.data.lines.map(l => l.id);
                    const last = r.data.lines[r.data.lines.length - 1];
                    c.onEvent({ event: "transcript.final", who: last.who, text: last.text, t0: last.t0, t1: last.t1, id: last.id });
                    c.onEvent({ event: "transcript.final", who: "mic", text: "said during the reload", t0: 900, t1: 901, id: "line-live" });
                    c.onEvent({ event: "transcript.edited", id: r.data.lines[0].id, text: "corrected during the reload", edited: true, heard: "" });
                });
            } else if (root.phase === 96) {
                root.out.reloadKeepsLiveSpeaker = c.lastSpeaker === "Dana";   // #233: the stored lines are Alex's
                root.out.reloadKeepsCorrection = c.transcript.get(0).body === "corrected during the reload";
                c.onEvent({ event: "transcript.final", who: "system", text: "late event", t0: 1, t1: 2, id: root.stored[0] });   // fetched already
                const shown = [];
                for (let i = 0; i < c.transcript.count; i++) shown.push(c.transcript.get(i).lineId);
                root.out.reloadShowsEachLineOnce = root.stored.length > 2 && JSON.stringify(shown) === JSON.stringify(root.stored.concat("line-early", "line-live"));
                if (!root.out.reloadShowsEachLineOnce) console.log("RELOAD " + JSON.stringify([root.stored, shown]));
                c.transcript.clear();
                c.openLine("past-chunk");
            } else if (root.phase === 98) {
                root.out.jumpKeepsSpeaker = c.viewingPast && c.transcript.count > 0 && c.lastSpeaker === "Dana";
                c.lastSpeaker = "";
                c.backToLatest();
            } else if (root.phase === 100) {
                root.out.reloadFindsStoredSpeaker = c.lastSpeaker === "Alex";
                // #242: a line that waits to be saved
                const w = root.waiting("wait-1", "a long line\n[Line shortened in the live view; the complete original is not saved yet.]", true);
                c.send("test.unsaved", { rows: [w] });
                c.onEvent(w);
            } else if (root.phase === 102) {
                let mark = root.find(card, "unsavedMark"), at = mark;
                while (at && at.unsaved === undefined) at = at.parent;
                root.out.unsavedMarked = !!mark && !!at && at.unsaved === "wait-1" && !at.actionable && !root.find(at, "lineMore");
                c.transcript.clear();   // a line that is shown needs no fetch
                c.openLine("past-chunk");
            } else if (root.phase === 104) {
                c.onEvent(root.waiting("wait-1", "again", false));
                root.out.unsavedNotInPast = c.viewingPast && root.withKey(c, "wait-1").length === 0;
                c.backToLatest();
            } else if (root.phase === 106) {
                const back = root.withKey(c, "wait-1");
                root.out.unsavedBackAfterJump = back.length === 1 && back[0].unsaved === "wait-1" && c.lineKey(c.transcript.get(c.transcript.count - 1)) === "wait-1";
                c.onEvent({ event: "transcript.saved", meeting: "another", ids: ["wait-1"] });
                root.out.otherMeetingSavedIgnored = root.withKey(c, "wait-1")[0].unsaved === "wait-1";
                c.send("test.store", {});
                c.onEvent({ event: "transcript.saved", meeting: "1", ids: ["wait-1"] });
                const now = root.withKey(c, "wait-1");
                root.out.savedInPlace = now.length === 1 && now[0].lineId === "wait-1" && now[0].unsaved === "" && /original is saved\.\]$/.test(now[0].body);
            } else if (root.phase === 108) {
                const item = root.rowItem(card, "wait-1");
                root.out.savedHasActions = !!item && item.actionable && !root.find(card, "unsavedMark");
                // Saved while a rebuild runs: its first reply still calls the line unsaved.
                const w2 = root.waiting("wait-2", "second wait", false);
                c.onEvent(w2);
                c.send("test.unsaved", { rows: [w2] });
                c.pageLines = 500;
                c.rebuild();
                c.send("test.store", {});
                c.onEvent({ event: "transcript.saved", meeting: "1", ids: ["wait-2"] });
            } else if (root.phase === 110) {
                const once = key => { const r = root.withKey(c, key); return r.length === 1 && r[0].lineId === key && r[0].unsaved === ""; };
                root.out.savedDuringRebuild = once("wait-1") && once("wait-2");
                // Saved after the first page and before the last one.
                const w3 = root.waiting("wait-3", "third wait", false);
                c.onEvent(w3);
                c.send("test.unsaved", { rows: [w3] });
                c.pageLines = 2;
                c.rebuild();
                c.send("transcript.get", { after_line: 0 }, function(r) {
                    root.savedBetween = c.rebuilding && root.withKey(c, "wait-3").length === 0;   // the first page is in, the last is not
                    c.send("test.store", {});
                    c.onEvent({ event: "transcript.saved", meeting: "1", ids: ["wait-3"] });
                });
            } else if (root.phase === 112) {
                const single = key => { const r = root.withKey(c, key); return r.length === 1 && r[0].lineId === key && r[0].unsaved === ""; };
                root.out.savedBetweenPages = root.savedBetween && !c.rebuilding && ["wait-1", "wait-2", "wait-3"].every(single);
                // Speech from a dropped connection comes late and is not saved yet.
                c.onEvent({ event: "transcript.partial", who: "mic", text: "unfinished", t0: 990, t1: 991 });
                const late = root.waiting("late-1", "said during the drop", false);
                late.t0 = c.transcript.get(1).t0; late.t1 = late.t0 + 1; late.late = true;
                c.onEvent(late);
                root.out.latePlaced = root.inPlace(c, "late-1") && root.unfinished(c) === 1;
                c.send("test.unsaved", { rows: [late] });
                c.rebuild();
            } else if (root.phase === 114) {
                root.out.lateUnsavedReload = root.inPlace(c, "late-1") && root.withKey(c, "late-1")[0].unsaved === "late-1";
                c.send("test.store", {});
                c.onEvent({ event: "transcript.saved", meeting: "1", ids: ["late-1"] });
                c.rebuild();
            } else if (root.phase === 116) {
                root.out.lateStoredReload = c.pageLines === 2 && root.inPlace(c, "late-1") && root.withKey(c, "late-1")[0].unsaved === "";
                c.onEvent({ event: "transcript.partial", who: "mic", text: "unfinished", t0: 990, t1: 991 });
                const was = !!root.find(card, "speechAway");
                c.onEvent({ event: "state", recording: true, speech_away: true });
                const sign = root.find(card, "speechAway");
                root.out.speechAwayShown = !was && !!sign && /recording goes on/.test(sign.tooltipText) && root.unfinished(c) === 0;
                c.onEvent({ event: "state", speech_away: false });
                root.out.speechAwayGone = !root.find(card, "speechAway");
                // A full view does not give up a newer line for an older one.
                const first = c.lineKey(c.transcript.get(0)), old = root.waiting("late-2", "too old to show", false);
                c.maxLines = c.transcript.count;
                old.t0 = 0; old.t1 = 0; old.late = true;
                c.onEvent(old);
                root.out.lateKeepsNewer = c.lineKey(c.transcript.get(0)) === first && c.transcript.count === c.maxLines;
                c.onEvent({ event: "session.reset" });
                root.out.resetForgetsSpeaker = c.lastSpeaker === "";   // #235
                console.log("LINES " + JSON.stringify(root.out));
                Qt.quit();
            }
        }
    }
}
