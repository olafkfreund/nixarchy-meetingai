pragma ComponentBehavior: Bound
// qmllint disable missing-property
// ^ qs.Commons / qs.Ui expose nested QtObjects (Style.spacing, Color.popups) the linter cannot type
import QtQuick
import qs.Commons
import qs.Commons as Commons

// Interviewer: the Question bank checklist (lives inside ItemsPanel's Flickable).
Column {
    id: qcol

    required property var daemon
    required property var theme

    signal prepareRequested()

    readonly property var qStatuses: [{ status: "asked", title: "Asked" }, { status: "covered", title: "Covered" }, { status: "skipped", title: "Skipped" }]
    // Every change of the list builds all rows again, so what is open and typed but not saved lives here, by question id (#253).
    property var opened: ({})
    property var drafts: ({})
    property string typing: ""   // the question whose note has the cursor
    // The rows' own list, so that a row knows when it only goes away because the list is built again: that is no end of typing.
    // An equal list keeps its rows, so comparing list objects would not tell.
    property var list: []
    property bool rebuilding: false
    readonly property var current: qcol.daemon.cand
    onCurrentChanged: { qcol.rebuilding = true; qcol.list = qcol.current ? qcol.current.questions : []; qcol.rebuilding = false; }
    readonly property string candId: qcol.daemon.cand && qcol.daemon.cand.candidate ? String(qcol.daemon.cand.candidate.id) : ""
    onCandIdChanged: { qcol.opened = ({}); qcol.drafts = ({}); qcol.typing = ""; }
    readonly property string ids: qcol.daemon.cand ? qcol.daemon.cand.questions.map(function(q) { return q.id; }).sort().join(" ") : ""
    onIdsChanged: {   // a question that is gone takes its unsaved text with it
        const has = function(id) { return !!qcol.daemon.cand && qcol.daemon.cand.questions.some(function(q) { return q.id === id; }); };
        for (const id in qcol.drafts) if (!has(id)) delete qcol.drafts[id];
        if (!has(qcol.typing)) qcol.typing = "";
    }
    onVisibleChanged: if (!qcol.visible) qcol.opened = ({})
    function openNote(id) { qcol.typing = id; qcol.opened = Object.assign({}, qcol.opened, { [id]: true }); }
    function saveNote(q) {   // once: the draft is gone before the client swaps the list
        const text = qcol.drafts[q.id];
        qcol.typing = "";
        if (text === undefined) return;
        delete qcol.drafts[q.id];
        if (text !== String(q.note || "")) { qcol.openNoteKept(q.id); qcol.daemon.updateQuestion(q.id, { note: text }); }
    }
    function openNoteKept(id) { if (!qcol.opened[id]) qcol.opened = Object.assign({}, qcol.opened, { [id]: true }); }   // an emptied note stays open

    spacing: Style.space(8)
    UiText { textFormat: Text.PlainText; text: "Question bank" + (qcol.daemon.cand ? "  " + qcol.daemon.cand.questions.filter(function(q) { return q.status !== "planned"; }).length + " of " + qcol.daemon.cand.questions.length + " reviewed" : ""); color: Commons.Color.popups.text; font.pixelSize: qcol.theme.caption; font.bold: true; }
    Row {   // nothing to ask yet: one step
        visible: !qcol.daemon.cand || qcol.daemon.cand.questions.length === 0
        spacing: qcol.theme.gap
        UiText { anchors.verticalCenter: parent.verticalCenter; textFormat: Text.PlainText; text: "No questions yet."; color: Commons.Color.popups.text; opacity: qcol.theme.dim; font.italic: true; font.pixelSize: qcol.theme.body }
        IconButton { objectName: "prepareCandidate"; ts: qcol.theme.ts; text: "Prepare candidate"; bordered: true; tooltipText: "Pick a candidate, attach their CV and the job description, generate questions"; onClicked: qcol.prepareRequested() }
    }
    Repeater {
        model: qcol.list
        Column {
            id: qrow
            required property var modelData
            width: qcol.width
            spacing: Style.space(2)
            Item {
                width: parent.width
                height: Math.max(qcol.theme.ctl, qtext.implicitHeight + Style.space(4))
                Row {
                    id: qacts
                    anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
                    spacing: qcol.theme.gap
                    IconButton {
                        objectName: "noteButton"
                        readonly property string questionId: qrow.modelData.id
                        ts: qcol.theme.ts
                        visible: !note.visible
                        text: "Note"
                        bordered: true
                        tooltipText: "Write down what the candidate said"
                        onClicked: { qcol.openNote(questionId); note.forceActiveFocus(); }
                    }
                    Row {   // one choice out of three
                        Repeater {
                            model: qcol.qStatuses
                            IconButton {
                                required property var modelData
                                ts: qcol.theme.ts
                                text: modelData.title
                                active: qrow.modelData.status === modelData.status
                                tooltipText: active ? "Back to planned" : "Mark " + modelData.status
                                onClicked: qcol.daemon.updateQuestion(qrow.modelData.id, { status: active ? "planned" : modelData.status })
                            }
                        }
                    }
                }
                UiText {
                    id: qtext
                    anchors.left: parent.left; anchors.right: qacts.left; anchors.rightMargin: Style.spacing.md
                    anchors.verticalCenter: parent.verticalCenter
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: qrow.modelData.text
                    color: Commons.Color.popups.text
                    opacity: qrow.modelData.status === "planned" ? 1 : qcol.theme.dim
                    font.pixelSize: qcol.theme.body
                    font.strikeout: qrow.modelData.status === "skipped"
                }
            }
            Input {   // evidence note: what the candidate said; never generated
                id: note
                objectName: "evidenceNote"
                readonly property string questionId: qrow.modelData.id
                visible: !!qrow.modelData.note || qcol.opened[questionId] === true || qcol.drafts[questionId] !== undefined
                ts: qcol.theme.ts
                width: parent.width
                placeholderText: "Evidence note"
                text: qcol.drafts[questionId] !== undefined ? qcol.drafts[questionId] : String(qrow.modelData.note || "")
                onTextEdited: qcol.drafts[questionId] = text   // in place: nothing else has to follow every key
                onActiveFocusChanged: if (activeFocus) qcol.typing = questionId
                onEditingFinished: if (!qcol.rebuilding) qcol.saveNote(qrow.modelData)
                // built again while typing: take the cursor back once the old rows are gone
                function resume() { if (visible && qcol.typing === questionId && !activeFocus) { forceActiveFocus(); cursorPosition = text.length; } }
                Component.onCompleted: if (qcol.typing === questionId) Qt.callLater(note.resume)
            }
        }
    }
}
