pragma ComponentBehavior: Bound
// qmllint disable missing-property
// ^ qs.Commons / qs.Ui expose nested QtObjects (Style.spacing, Color.popups) the linter cannot type
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// Conversation top: the transcript toggle and, below it, the transcript with archived
// answers in one virtualized list (capped at 500 rows by Client). The parent anchors
// it to the top and sets `height` to the y of the card below it.
Item {
    id: root

    required property var daemon
    required property var theme
    required property var themedLinks
    required property bool open
    signal toggled()

    readonly property real barHeight: tbar.height + (hint.visible ? hint.height + Style.spacing.md : 0)   // the toggle, and the hint while there is nothing to list
    readonly property string iDown: String.fromCodePoint(0xf0140)
    readonly property string iRight: String.fromCodePoint(0xf0142)

    // The log's columns. Widths follow the font; with too little left for the text, time and speaker stand above it.
    FontMetrics { id: fm; font.family: Style.font.family; font.pixelSize: root.theme.bodySmall }
    // TextMetrics, not fm.advanceWidth(): a function's result does not follow a new text size
    TextMetrics { id: timeTm; font: fm.font; text: "0:00:00" }
    TextMetrics { id: nameTm; font.family: Style.font.family; font.pixelSize: root.theme.bodySmall; font.bold: true; text: "0".repeat(14) }
    TextMetrics { id: leastTm; font: fm.font; text: "0".repeat(40) }
    readonly property real colGap: Math.round(Style.space(10) * root.theme.ts)
    readonly property real timeW: Math.ceil(timeTm.advanceWidth)
    readonly property real nameW: Math.ceil(nameTm.advanceWidth)
    readonly property real textX: root.timeW + root.nameW + root.colGap * 2
    readonly property real textW: Math.floor(root.width - root.textX - root.theme.ctl - root.colGap)   // the row's button stands at the end
    readonly property bool folded: root.textW < leastTm.advanceWidth
    readonly property real lineH: Math.ceil(fm.height * root.theme.leading)
    readonly property real lineTop: Math.max(0, Math.round((root.theme.ctl - root.lineH) / 2))   // the first line stands level with the row's button

    // What the parent leaves the list at least, below the toggle: one speaker and two lines (#254). From font sizes only, never from
    // this item's own height, which hangs on the cards below.
    readonly property real least: (root.folded ? root.theme.ctl + Style.spacing.xs : root.lineTop * 2) + root.lineH * 2 + Style.spacing.md + (root.daemon.viewingPast ? backBtn.height + Style.spacing.xs : 0)

    Row {   // transcript toggle
        id: tbar
        anchors.top: parent.top
        IconButton { ts: root.theme.ts; iconText: root.open ? root.iDown : root.iRight; text: "Transcript"; tooltipText: root.open ? "Collapse the transcript" : "Expand the transcript"; onClicked: root.toggled() }
    }

    UiText {   // nothing yet: one line under the toggle, and NOW moves up to it
        id: hint
        visible: root.open && root.daemon.connected && root.daemon.transcript.count === 0
        anchors { left: parent.left; right: parent.right; top: tbar.bottom; topMargin: Style.spacing.xs }
        textFormat: Text.PlainText
        text: root.daemon.recording ? "Listening for speech\u2026" : "Press record to start"
        color: Commons.Color.popups.text
        opacity: root.theme.dim
        font.italic: true
        font.pixelSize: root.theme.bodySmall
    }

    // Scrolls to a line (Client.lineRequested) and outlines it for 2 s; no animation, so reduceMotion needs nothing.
    function jumpTo(id) {
        var m = root.daemon.transcript;
        for (let i = 0; i < m.count; i++) {
            if (m.get(i).lineId !== id) continue;
            const at = i;
            if (!root.open) root.toggled();
            tlist.follow = false;
            m.setProperty(at, "flash", true);
            flashTimer.restart();
            Qt.callLater(function() { tlist.positionViewAtIndex(at, ListView.Center); });
            return;
        }
    }
    Connections { target: root.daemon; function onLineRequested(id) { root.jumpTo(id); } }
    Timer {
        id: flashTimer
        interval: 2000
        onTriggered: { var m = root.daemon.transcript; for (let i = 0; i < m.count; i++) if (m.get(i).flash) m.setProperty(i, "flash", false); }
    }

    Item {
        visible: root.open && root.height > tbar.height + Style.spacing.md   // the smallest window at large text has no room
        anchors { top: tbar.bottom; left: parent.left; right: parent.right; bottom: parent.bottom; bottomMargin: Style.spacing.md }
        IconButton {   // the rows are a window around a searched line; live lines are only counted
            id: backBtn
            objectName: "backToLatest"
            ts: root.theme.ts
            visible: root.daemon.viewingPast
            anchors { bottom: tlist.top; bottomMargin: Style.spacing.xs; left: parent.left }
            text: "Back to latest (" + root.daemon.pastNew + " new)"
            bordered: true
            tooltipText: "Return to the live transcript"
            onClicked: { tlist.follow = true; root.daemon.backToLatest(); }
        }
        ListView {
            id: tlist
            anchors { bottom: parent.bottom; left: parent.left; right: parent.right }
            // contentHeight is estimated from the delegates in view, which depend on height: read it one tick late
            property real fitH: 0
            height: Math.min(fitH, parent.height - (backBtn.visible ? backBtn.height + Style.spacing.xs : 0))
            clip: true
            spacing: Style.space(2)   // a row is a control tall already
            model: root.daemon.transcript
            property bool follow: true
            // Exact bottom; positionViewAtEnd works from estimated delegate heights.
            function toEnd() { if (follow) contentY = originY + Math.max(0, contentHeight - height); }
            onContentHeightChanged: Qt.callLater(function() { fitH = contentHeight; toEnd(); })
            onHeightChanged: Qt.callLater(toEnd)   // the NOW panel grows and shrinks the list
            onMovementEnded: follow = atYEnd
            delegate: Item {
                id: row
                required property string who
                required property string speaker
                required property string body
                required property bool partial
                required property real t0
                required property string lineId
                required property string speakerKey
                required property string sources
                required property int citeMax
                required property int citeNotes
                required property bool changedAfter
                required property bool edited
                required property string heard
                required property bool bookmarked
                required property bool shortened
                required property string unsaved   // not stored yet (#242)
                required property bool flash
                property bool expanded: false
                property bool editing: false
                property bool correcting: false   // the Correct field is open
                property bool more: false         // the row's actions are shown
                readonly property bool actionable: lineId !== "" && !partial && !answer
                readonly property bool renamable: who === "system" && speakerKey !== "" && !partial
                readonly property bool answer: who === "answer"
                readonly property bool said: who === "mic" || who === "system" || who === "room" || who === "asked"
                readonly property string label: who === "asked" ? "You asked" : who === "mic" ? "You" : who === "room" ? "Room" : (speaker !== "" ? speaker : "Them")
                readonly property string stamp: !partial && t0 >= 0 && who !== "asked" ? root.daemon.fmtTime(t0) : ""
                readonly property string shown: root.daemon.stripCites(body, citeMax, citeNotes)
                width: ListView.view.width
                height: answer ? card2.height : said ? logRow.height : err.implicitHeight
                // Markdown and line height settle after layout; keep the end pinned while following.
                onHeightChanged: Qt.callLater(tlist.toEnd)
                Rectangle {   // one line of the talk: time, speaker, text (#254); the frame only marks a line that was jumped to
                    id: logRow
                    objectName: "logRow"
                    visible: row.said
                    width: parent.width
                    height: Math.ceil(lcol.y + lcol.implicitHeight + (root.folded ? Style.spacing.xs : root.lineTop))
                    radius: root.theme.radius
                    border.width: row.flash ? 2 : 0
                    border.color: Commons.Color.accent
                    color: "transparent"
                    // While the start of a long line is scrolled away, its speaker stays at the top of the list.
                    readonly property real stick: Math.round(Math.max(0, Math.min(tlist.contentY - row.y, logRow.height - root.theme.ctl)))
                    Rectangle { visible: root.folded && logRow.stick > 0; z: 1; y: logRow.stick; width: parent.width; height: root.theme.ctl; color: Commons.Color.popups.background }   // the text goes under it
                    UiText {
                        id: rowTime
                        z: 2
                        objectName: "rowTime"
                        visible: text !== ""
                        y: root.lineTop + logRow.stick
                        width: root.folded ? implicitWidth : root.timeW
                        horizontalAlignment: Text.AlignRight
                        textFormat: Text.PlainText
                        text: row.stamp
                        color: Commons.Color.popups.text
                        opacity: root.theme.dim
                        font.pixelSize: root.theme.bodySmall
                        lineHeight: root.theme.leading
                    }
                    UiText {
                        id: blabel
                        objectName: "bubbleLabel"
                        x: !root.folded ? root.timeW + root.colGap : rowTime.visible ? rowTime.width + root.colGap : 0
                        y: root.lineTop + logRow.stick
                        z: 2
                        width: Math.min(Math.ceil(implicitWidth), root.nameW)
                        elide: Text.ElideRight
                        mayCut: true   // a long name; the hint has it in full
                        textFormat: Text.PlainText
                        text: row.label
                        color: Commons.Color.popups.text
                        font.pixelSize: root.theme.bodySmall
                        lineHeight: root.theme.leading
                        font.bold: true
                        font.underline: row.renamable && lmouse.containsMouse
                        Accessible.role: row.renamable ? Accessible.Button : Accessible.StaticText
                        Accessible.name: row.renamable ? "Rename " + row.label : row.label
                        Accessible.onPressAction: { if (row.renamable) row.editing = true; }
                        MouseArea {
                            id: lmouse
                            objectName: "renameLabel"
                            readonly property string tip: [blabel.truncated ? row.label : "", row.renamable && row.speakerKey === "them" ? "All remote speakers (this engine does not tell them apart)" : ""].filter(function(h) { return h !== ""; }).join("\n")
                            anchors.fill: parent
                            enabled: row.renamable || blabel.truncated
                            hoverEnabled: true
                            cursorShape: row.renamable ? Qt.PointingHandCursor : Qt.ArrowCursor
                            onClicked: { if (row.renamable) { row.more = false; row.editing = true; } }
                            ToolTip.visible: containsMouse && tip !== ""
                            ToolTip.text: tip
                        }
                    }
                    IconButton {
                        objectName: "rowMore"
                        visible: row.actionable
                        anchors.right: parent.right
                        y: logRow.stick; z: 2
                        ts: root.theme.ts
                        text: "\u22ef"
                        Accessible.name: "more"
                        tooltipText: "Correct, bookmark or ask about this line"
                        onClicked: { row.more = !row.more; row.correcting = false; }
                    }
                    Column {
                        id: lcol
                        x: root.folded ? 0 : root.textX
                        y: root.folded ? root.theme.ctl : root.lineTop
                        width: root.folded ? parent.width : root.textW
                        spacing: Style.space(3)
                        UiText {
                            id: btxt
                            objectName: "rowText"
                            visible: !row.correcting
                            width: parent.width
                            textFormat: Text.PlainText
                            wrapMode: Text.Wrap
                            text: row.body
                            color: Commons.Color.popups.text
                            font.italic: row.partial
                            font.pixelSize: root.theme.bodySmall
                            lineHeight: root.theme.leading
                        }
                        Row {   // only what is true of this line
                            visible: row.bookmarked || row.unsaved !== "" || row.edited
                            spacing: Style.spacing.md
                            UiText {
                                objectName: "bookmarkStar"
                                visible: row.bookmarked
                                anchors.verticalCenter: parent.verticalCenter
                                textFormat: Text.PlainText
                                text: "\u2605"
                                color: Commons.Color.accent
                                font.pixelSize: root.theme.caption
                                Accessible.role: Accessible.StaticText
                                Accessible.name: "Bookmarked"
                            }
                            UiText {
                                objectName: "unsavedMark"
                                visible: row.unsaved !== ""
                                anchors.verticalCenter: parent.verticalCenter
                                textFormat: Text.PlainText
                                text: "Not saved yet"
                                color: Commons.Color.popups.text
                                opacity: root.theme.dim
                                font.italic: true
                                font.pixelSize: root.theme.caption
                                Accessible.role: Accessible.StaticText
                                Accessible.name: "Not saved yet"
                            }
                            UiText {
                                objectName: "editedMark"
                                visible: row.edited
                                anchors.verticalCenter: parent.verticalCenter
                                textFormat: Text.PlainText
                                text: "edited"
                                color: Commons.Color.popups.text
                                opacity: root.theme.dim
                                font.italic: true
                                font.pixelSize: root.theme.caption
                                Accessible.role: Accessible.StaticText
                                Accessible.name: row.heard !== "" ? "Edited, heard: " + row.heard : "Edited"
                                MouseArea {
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    ToolTip.visible: containsMouse && row.heard !== ""
                                    ToolTip.text: "Heard: " + row.heard
                                }
                            }
                        }
                        Input {
                            id: renameInput
                            objectName: "renameInput"
                            ts: root.theme.ts
                            visible: row.editing
                            width: parent.width
                            accessibleName: "Speaker name"
                            maximumLength: 60
                            onVisibleChanged: { if (visible) { text = row.speaker; forceActiveFocus(); selectAll(); } }
                            onAccepted: { root.daemon.send("speakers.rename", { key: row.speakerKey, name: text.trim() }); row.editing = false; }
                            onActiveFocusChanged: { if (!activeFocus) row.editing = false; }
                            Keys.onEscapePressed: function(e) { row.editing = false; e.accepted = true; }
                        }
                        Input {
                            id: correctInput
                            objectName: "correctInput"
                            ts: root.theme.ts
                            visible: row.correcting
                            width: parent.width
                            accessibleName: "Correct this line"
                            maximumLength: 32000
                            onVisibleChanged: { if (visible) { text = row.body; forceActiveFocus(); selectAll(); } }
                            onAccepted: {
                                var t = text.trim();
                                if (t !== "" && t !== row.body) root.daemon.send("transcript.edit", { id: row.lineId, text: t });
                                row.correcting = false; row.more = false;
                            }
                            onActiveFocusChanged: { if (!activeFocus) row.correcting = false; }
                            Keys.onEscapePressed: function(e) { row.correcting = false; e.accepted = true; }
                        }
                        Flow {
                            id: acts
                            visible: row.more && row.actionable && !row.correcting
                            width: parent.width
                            spacing: Style.spacing.xs
                            IconButton {
                                id: copyLine
                                objectName: "copyLine"
                                property bool copied: false
                                ts: root.theme.ts
                                bordered: true
                                text: copied ? "Copied" : "Copy"
                                tooltipText: "Copy this line"
                                function done(t) { root.daemon.copy(t); copied = true; copiedLine.restart(); }
                                // A shortened row shows a preview: copy the saved line instead.
                                onClicked: {
                                    if (!row.shortened) { done(row.body); return; }
                                    root.daemon.send("transcript.get", { around: row.lineId, limit: 1 }, function(r) {
                                        var l = r.ok && r.data ? (r.data.lines || []).find(function(x) { return x.id === row.lineId; }) : null;
                                        if (l) copyLine.done(String(l.text));
                                    });
                                }
                                Timer { id: copiedLine; interval: 1500; onTriggered: { copyLine.copied = false; row.more = false; } }
                            }
                            IconButton { objectName: "correctLine"; ts: root.theme.ts; bordered: true; visible: !row.shortened; text: "Correct"; tooltipText: "Fix what was heard"; onClicked: row.correcting = true }
                            IconButton { objectName: "bookmarkLine"; ts: root.theme.ts; bordered: true; text: "Bookmark"; tooltipText: row.bookmarked ? "Remove the bookmark" : "Mark this moment"; onClicked: { root.daemon.send("bookmark.set", { line: row.lineId, on: !row.bookmarked }); row.more = false; } }
                            IconButton { objectName: "askLine"; ts: root.theme.ts; bordered: true; text: "Ask"; tooltipText: "Ask about this line"; onClicked: { root.daemon.quote = { line: row.lineId, label: (row.speaker !== "" ? row.speaker : row.label) + " \u00b7 " + root.daemon.fmtTime(row.t0) + " \u00b7 " + row.body.slice(0, 80) }; row.more = false; } }
                        }
                    }
                }
                Rectangle {   // an earlier answer: accent stripe, label, markdown
                    id: card2
                    visible: row.answer
                    width: parent.width
                    height: ansCol.implicitHeight + root.theme.padY * 1.5
                    radius: root.theme.radius
                    border.width: row.flash ? 2 : 0
                    border.color: Commons.Color.accent
                    color: Qt.alpha(Commons.Color.accent, 0.08)
                    Rectangle { width: Style.space(4); height: parent.height - root.theme.radius; anchors.verticalCenter: parent.verticalCenter; x: Style.spacing.xs; radius: width / 2; color: Commons.Color.accent }
                    Column {
                        id: ansCol
                        x: root.theme.padX; y: root.theme.padY * 0.75
                        width: parent.width - root.theme.padX * 2
                        spacing: Style.space(4)
                        RowLayout {
                            width: parent.width
                            UiText { Layout.fillWidth: true; textFormat: Text.PlainText; text: "Suggested answer"; color: Commons.Color.popups.text; opacity: root.theme.dim; font.pixelSize: root.theme.caption; font.bold: true; }
                            IconButton { objectName: "answerToggle"; ts: root.theme.ts; bordered: true; visible: row.expanded || ansText.truncated; text: row.expanded ? "Hide" : "Show"; tooltipText: row.expanded ? "Collapse the answer" : "Show the whole answer"; onClicked: row.expanded = !row.expanded }
                        }
                        UiText {
                            id: ansText
                            width: parent.width
                            // earlier answers fold to two plain lines; Show brings the Markdown back
                            textFormat: row.expanded ? Text.MarkdownText : Text.PlainText
                            wrapMode: Text.Wrap
                            maximumLineCount: row.expanded ? 100000 : 2
                            mayCut: !row.expanded   // folded to two lines; Show opens it
                            elide: row.expanded ? Text.ElideNone : Text.ElideRight
                            // safeMarkdown in both cases, last: on Show, the folded text is drawn as Markdown for a moment
                            text: row.expanded ? root.themedLinks(root.daemon.safeMarkdown(row.shown)) : root.daemon.safeMarkdown(String(row.shown).replace(/\*+|__|`/g, "").replace(/^#+\s*/gm, "").replace(/^\s*[-*]\s+/gm, "\u2022 ").replace(/\s*\n+\s*/g, "  "))
                            color: Commons.Color.popups.text
                            linkColor: Commons.Color.accent
                            font.pixelSize: root.theme.bodySmall
                            lineHeight: root.theme.leading
                            onLinkActivated: function(link) { root.daemon.openAnswerLink(link); }
                        }
                        Sources {
                            objectName: "answerSources"
                            width: parent.width
                            daemon: root.daemon
                            theme: root.theme
                            sources: row.sources
                            citeMax: row.citeMax
                            citeNotes: row.citeNotes
                        }
                        UiText {
                            objectName: "namesChanged"
                            visible: row.changedAfter
                            width: parent.width
                            textFormat: Text.PlainText
                            wrapMode: Text.Wrap
                            text: "Names or lines changed after this answer"
                            color: Commons.Color.popups.text
                            opacity: root.theme.dim
                            font.italic: true
                            font.pixelSize: root.theme.caption
                        }
                    }
                }
                ErrorText {
                    id: err
                    failed: row.who === "error"
                    visible: !row.answer && !row.said
                    width: parent.width
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: row.who === "error" ? "Error: " + row.body : row.body
                    color: Commons.Color.popups.text
                    opacity: row.who === "notice" ? root.theme.dim : 1
                    font.italic: row.who === "notice"
                    font.pixelSize: (row.who === "notice" ? Style.font.caption : Style.font.bodySmall) * root.theme.ts
                }
            }
        }
    }
}
