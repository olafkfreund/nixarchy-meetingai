pragma ComponentBehavior: Bound
// qmllint disable missing-property
// ^ qs.Commons / qs.Ui expose nested QtObjects (Style.spacing, Color.popups) the linter cannot type
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// NOW: who asked, the question, and the answer larger than the transcript.
// The parent sets visibility, anchors and height; `nowWant` is the height the content wants.
Rectangle {
    id: root

    required property var daemon
    required property var theme
    required property var themedLinks
    // Collapsed: only the header line, so the transcript gets the room.
    required property bool open
    property bool compact: false   // the compact view (#138): always open, no card chrome, only the question and the answer
    readonly property real pad: root.compact ? 0 : root.theme.padY
    readonly property real headH: root.compact ? 0 : nowHead.height + nowCol.spacing
    function copyNow() { root.daemon.copy(root.daemon.stripCites(root.daemon.now.body, root.daemon.now.citeMax || 0, root.daemon.now.citeNotes || 0)); }
    signal toggled()
    readonly property string iDown: String.fromCodePoint(0xf0140)
    readonly property string iRight: String.fromCodePoint(0xf0142)

    readonly property real extras: (nowWait.visible ? nowWait.height + nowCol.spacing : 0) + (nowErr.visible ? nowErr.implicitHeight + nowCol.spacing : 0) + (nowSrc.visible ? nowSrc.height + nowCol.spacing : 0) + (nowRenamed.visible ? nowRenamed.implicitHeight + nowCol.spacing : 0) + (draftGmail.visible ? draftGmail.implicitHeight + nowCol.spacing : 0)
    readonly property real answerRoom: nowFlick.visible ? nowFlick.height : 0   // tests: how much of the answer is on screen (#138)
    readonly property real qH: nowQ.visible ? nowQ.implicitHeight + nowCol.spacing : 0
    readonly property real nowWant: !root.open ? nowHead.height + root.pad * 2 : root.headH + root.qH + answerText.height + root.extras + root.pad * 2
    // The least that is of use: title, question, two lines of the answer and what stands under it (#254).
    readonly property real nowLeast: !root.open ? root.nowWant : Math.min(root.nowWant, root.headH + root.qH + root.extras + root.pad * 2 + root.answerLine * 2)
    readonly property real answerLine: Math.ceil(answerFm.height * root.theme.leading)
    // A new answer fades in with its first words, not when it is asked: there is no text yet (#255).
    FadeIn { id: fade; daemon: root.daemon; target: nowFlick }
    readonly property string body: root.daemon.now.body
    property int shownTurn: -1
    onBodyChanged: {
        const turn = root.body === "" ? -1 : root.daemon.now.turn;
        if (root.body !== "" && turn !== root.shownTurn && root.shownTurn !== -2) fade.play();   // -2: taken up again after a reconnect, its number comes later
        root.shownTurn = turn;
    }
    onOpenChanged: { if (root.open) fade.play(); }
    FontMetrics { id: answerFm; font.family: root.theme.family; font.pixelSize: root.theme.nowBody }

    radius: root.theme.radius
    color: root.compact ? "transparent" : Qt.alpha(Commons.Color.accent, 0.12)
    Rectangle { visible: !root.compact; width: Style.space(4); height: parent.height - root.theme.radius; anchors.verticalCenter: parent.verticalCenter; x: Style.spacing.xs; radius: width / 2; color: Commons.Color.accent }
    Column {
        id: nowCol
        x: root.compact ? 0 : root.theme.padX; y: root.pad
        width: parent.width - x * 2
        spacing: Style.space(8)
        Row {   // the state and the model are in the status line (#254)
            id: nowHead
            visible: !root.compact
            spacing: root.theme.gap
            IconButton { objectName: "nowToggle"; ts: root.theme.ts; anchors.verticalCenter: parent.verticalCenter; iconText: root.open ? root.iDown : root.iRight; text: "Now"; tooltipText: root.open ? "Collapse the answer card" : "Expand the answer card"; onClicked: root.toggled() }
        }
        UiText {
            id: nowQ
            width: parent.width
            visible: root.open && root.daemon.now.question !== ""
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            maximumLineCount: root.compact ? 1 : 2
            elide: Text.ElideRight
            mayCut: true
            text: root.daemon.now.asker + " asked: " + root.daemon.now.question
            color: Commons.Color.popups.text
            font.pixelSize: root.theme.body
            font.bold: true
        }
        Rectangle {   // "Waiting": between the question being sent and the first words of the answer
            id: nowWait
            visible: root.open && root.daemon.answering && root.daemon.now.body === "" && !root.daemon.now.error
            width: parent.width
            height: Style.space(3)
            radius: height / 2
            color: Qt.alpha(Commons.Color.accent, 0.25)
            clip: true
            Accessible.role: Accessible.ProgressBar
            Accessible.name: "Waiting for the answer"
            Rectangle {
                id: sweep
                objectName: "sweep"
                width: parent.width * 0.3; height: parent.height; radius: height / 2
                color: Commons.Color.accent
                NumberAnimation on x { from: -sweep.width; to: nowWait.width; duration: 1200; loops: Animation.Infinite; running: nowWait.visible && !fade.still }
            }
        }
        RowLayout {   // a failed answer: the reason and Retry, where the answer would have been
            id: nowErr
            visible: root.open && !!root.daemon.now.error
            width: parent.width
            spacing: root.theme.gap
            ErrorText { objectName: "nowError"; surface: root.compact ? Commons.Color.popups.background : Qt.tint(Commons.Color.popups.background, root.color); Layout.fillWidth: true; Layout.alignment: Qt.AlignVCenter; textFormat: Text.PlainText; wrapMode: Text.Wrap; text: "Error: " + String(root.daemon.now.error || ""); color: Commons.Color.popups.text; font.pixelSize: root.theme.body }
            IconButton { objectName: "retry"; ts: root.theme.ts; Layout.alignment: Qt.AlignVCenter; visible: root.daemon.lastAsk !== null && !root.daemon.now.automatic; text: "Retry"; bordered: true; tooltipText: "Ask the same question again"; onClicked: root.daemon.retry() }
        }
        Flickable {
            id: nowFlick
            objectName: "nowFlick"
            visible: root.open
            width: parent.width
            height: Math.max(0, Math.min(answerText.height, root.height - root.headH - root.qH - root.extras - root.pad * 2))
            contentHeight: answerText.height
            clip: true
            // a body taller than its box shows a scroll bar, so nobody reads half an answer without knowing
            ScrollBar.vertical: ScrollBar { policy: nowFlick.contentHeight > nowFlick.height + 1 ? ScrollBar.AlwaysOn : ScrollBar.AlwaysOff }
            // Follow the tail while streaming; a finished answer is read from its top.
            Binding { target: nowFlick; property: "contentY"; value: root.daemon.answering ? Math.max(0, nowFlick.contentHeight - nowFlick.height) : 0; restoreMode: Binding.RestoreNone }
            UiText {
                id: answerText
                width: parent.width - Style.space(10)   // room for the scroll bar
                textFormat: Text.MarkdownText
                wrapMode: Text.Wrap
                text: root.themedLinks(root.daemon.safeMarkdown(root.daemon.stripCites(root.daemon.now.body, root.daemon.now.citeMax || 0, root.daemon.now.citeNotes || 0)))
                color: Commons.Color.popups.text
                linkColor: Commons.Color.accent
                font.pixelSize: root.theme.nowBody
                lineHeight: root.theme.leading
                onLinkActivated: function(link) { root.daemon.openAnswerLink(link); }
            }
        }
        IconButton {   // a finished follow-up email as a Gmail draft, never sent (#154)
            bordered: true
            id: draftGmail
            objectName: "draftGmail"
            property string result: ""
            property bool saving: false
            visible: root.open && root.daemon.state.gmail_drafts_ready === true && root.daemon.now.draftable === true && !root.daemon.answering && root.daemon.now.body !== ""
            ts: root.theme.ts
            text: saving ? "Saving…" : (result !== "" ? result : "Draft in Gmail")
            enabled: !saving
            tooltipText: "Save this email as a draft in Gmail, to the invitees; you send it from Gmail"
            onClicked: {
                saving = true;
                result = "";
                root.daemon.gmailDraft(root.daemon.now.turn, function(ok, text) { draftGmail.saving = false; draftGmail.result = text; draftShown.restart(); });
            }
            Timer { id: draftShown; interval: 3000; onTriggered: draftGmail.result = "" }
        }
        Sources {
            id: nowSrc
            objectName: "nowSources"
            width: parent.width
            daemon: root.daemon
            theme: root.theme
            show: root.open
            chips: !root.compact   // compact keeps only the "No meeting lines cited" caption
            sources: root.daemon.now.sources || ""
            citeMax: root.daemon.now.citeMax || 0
            citeNotes: root.daemon.now.citeNotes || 0
            done: !root.daemon.answering && root.daemon.now.body !== "" && !root.daemon.now.error
        }
        UiText {
            id: nowRenamed
            objectName: "nowNamesChanged"
            visible: root.open && root.daemon.now.changedAfter === true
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
    IconButton {   // shown once the answer has text, while it streams too
        bordered: true
        id: copyAnswer
        objectName: "copyAnswer"
        anchors.right: parent.right; anchors.rightMargin: root.theme.padX; y: nowCol.y   // in the title line
        property bool copied: false
        visible: root.open && !root.compact && root.daemon.now.body !== ""   // compact: in its header
        ts: root.theme.ts
        text: copied ? "Copied" : "Copy"
        tooltipText: "Copy the answer"
        onClicked: { root.copyNow(); copied = true; copiedAnswer.restart(); }
        Timer { id: copiedAnswer; interval: 1500; onTriggered: copyAnswer.copied = false }
    }
}
