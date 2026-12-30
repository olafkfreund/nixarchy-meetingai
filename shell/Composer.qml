pragma ComponentBehavior: Bound
// qmllint disable missing-property
// ^ qs.Commons / qs.Ui expose nested QtObjects (Style.spacing, Color.popups) the linter cannot type
import QtQuick
import QtQuick.Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// Question box. Grows to 5 lines then scrolls; Enter sends, Shift+Enter adds
// a line. Code and large pastes become chips; files go as paths.
Item {
    id: root

    required property var theme
    // Nerd Font Material Design glyphs (nf-md-*)
    readonly property string iBulb: String.fromCodePoint(0xf0336)
    readonly property string iAttach: String.fromCodePoint(0xf03e2)
    readonly property string iCamera: String.fromCodePoint(0xf0100)
    readonly property string iSend: String.fromCodePoint(0xf048a)
    readonly property int bigPaste: 2000
    property var chips: []   // { kind: "text"|"file", label, text?, path? }
    signal submit(string text, var chips)
    signal note(string text)        // a line starting with "-" and nothing attached: a typed note (#128)
    property string noteStatus: ""  // "Noted · 12:34" or the error, under the field
    signal preview(string text)
    signal screenshot()
    property bool captured: false   // a screenshot waits for the next question (daemon state.capture)
    signal clearCapture()
    signal quick()
    property var quote: null       // {line, label}: Ask put a transcript line here
    signal clearQuote()
    property bool optionsOpen: false   // the meeting options (language, auto screenshots, series), closed until asked for
    property string optionsLabel: ""   // the meeting language, on the button
    property bool team: false      // team meeting mode: show the series picker
    property var seriesList: []    // series.list rows
    property string seriesId: ""
    property bool seriesLocked: false
    property string seriesError: ""    // the last failed series change, shown under the picker
    signal seriesPicked(string id)         // "" = no series
    signal seriesCreated(string name)
    signal pickerShown(string name, bool shown)   // a file picker opened or closed (#162)
    property int picks: 0   // how many suggestions there are to pick from
    signal pick(int n)   // 1..3 typed into an empty composer: choose that suggestion
    // The "/" picker (#129): recipes, and Catch me up while recording.
    property var recipes: []         // recipes.list rows
    property bool recording: false
    signal runRecipe(int id, string name)
    signal catchUp()
    property bool pickerDismissed: false   // Escape closes the list and keeps the text
    property int picked: 0                 // the highlighted entry
    readonly property bool slashing: input.text.charAt(0) === "/" && root.chips.length === 0 && !root.captured && !root.quote
    readonly property var matches: {
        if (!root.slashing) return [];
        var words = input.text.slice(1).toLowerCase().split(/\s+/).filter(function(w) { return w !== ""; });
        var all = (root.recording ? [{ kind: "catchup", id: -1, name: "Catch me up" }] : [])
            .concat(root.recipes.map(function(r) { return { kind: "recipe", id: r.id, name: String(r.name) }; }));
        // At most 8 rows, so the list never outgrows the overlay; typing narrows it.
        return all.filter(function(e) { var n = e.name.toLowerCase(); return words.every(function(w) { return n.indexOf(w) >= 0; }); }).slice(0, 8);
    }
    readonly property bool pickerOpen: root.matches.length > 0 && !root.pickerDismissed
    // The field's keys; tests call it with a synthetic event to drive the same code.
    function fieldKey(e) {
        if (root.pickerOpen) {
            if (e.key === Qt.Key_Down || e.key === Qt.Key_Up) {
                const n = root.matches.length;
                root.picked = (root.picked + (e.key === Qt.Key_Down ? 1 : n - 1)) % n;
                e.accepted = true;
                return;
            }
            if ((e.key === Qt.Key_Return || e.key === Qt.Key_Enter) && !(e.modifiers & Qt.ShiftModifier)) {
                root.runEntry(root.matches[Math.min(root.picked, root.matches.length - 1)]);
                e.accepted = true;
                return;
            }
            if (e.key === Qt.Key_Escape) {
                root.pickerDismissed = true;
                e.accepted = true;
                return;
            }
        }
        if (root.empty && e.key >= Qt.Key_1 && e.key < Qt.Key_1 + Math.min(3, root.picks) && !(e.modifiers & ~Qt.KeypadModifier)) {
            root.pick(e.key - Qt.Key_0);
            e.accepted = true;
            return;
        }
        if ((e.key === Qt.Key_Return || e.key === Qt.Key_Enter) && !(e.modifiers & Qt.ShiftModifier)) {
            root.send();
            e.accepted = true;
        }
    }

    function runEntry(e) {
        if (e.kind === "catchup") root.catchUp(); else root.runRecipe(e.id, e.name);
        input.text = "";
    }
    readonly property bool empty: input.text.trim() === "" && root.chips.length === 0 && !root.captured && !root.quote

    implicitHeight: col.implicitHeight

    function addChip(chip) { root.chips = root.chips.concat([chip]); }

    function focusInput() { input.forceActiveFocus(); }
    function restoreNote(text) { if (input.text === "") input.text = "- " + text; }   // a rejected note comes back to fix

    function send() {
        var t = input.text.trim();
        if (t === "" && root.chips.length === 0 && !root.captured && !root.quote) return;
        // Anything attached keeps the line a question, so nothing attached is dropped.
        if (t.charAt(0) === "-" && root.chips.length === 0 && !root.captured && !root.quote) {
            const n = t.slice(1).trim();
            if (n === "") return;
            root.note(n);
            input.text = "";
            return;
        }
        root.submit(t, root.chips);
        input.text = "";
        root.chips = [];
    }

    Column {
        id: col
        width: parent.width
        spacing: Style.spacing.xs

        Flow {
            width: parent.width
            spacing: Style.spacing.xs
            visible: root.chips.length > 0 || root.captured || !!root.quote

            Row {   // the line Ask quoted
                visible: !!root.quote
                IconButton { ts: root.theme.ts; objectName: "quoteChip"; text: root.quote ? root.quote.label : ""; bordered: true; elidable: true; tooltipText: "The question is about this line" }
                IconButton { ts: root.theme.ts; text: "\u00d7"; tooltipText: "Remove"; Accessible.name: "Remove quoted line"; onClicked: root.clearQuote() }
            }

            Row {   // the screenshot taken with the camera button or the screenshot key
                visible: root.captured
                IconButton { ts: root.theme.ts; objectName: "captureChip"; iconText: root.iCamera; text: "Screenshot"; bordered: true; tooltipText: "Sent with your next question" }
                IconButton { ts: root.theme.ts; text: "\u00d7"; tooltipText: "Remove"; Accessible.name: "Remove screenshot"; onClicked: root.clearCapture() }
            }
            Repeater {
                model: root.chips
                Row {
                    id: chip
                    required property var modelData
                    required property int index
                    IconButton { ts: root.theme.ts;
                        text: chip.modelData.label
                        bordered: true
                        onClicked: if (chip.modelData.kind === "text") root.preview(chip.modelData.text)
                    }
                    IconButton {
                        ts: root.theme.ts
                        text: "\u00d7"
                        tooltipText: "Remove"
                        Accessible.name: "Remove " + chip.modelData.label
                        onClicked: root.chips = root.chips.filter(function(c, i) { return i !== chip.index; })
                    }
                }
            }
        }

        RowLayout {   // series: only in team mode; "New series..." reveals a name field
            visible: root.team && root.optionsOpen
            width: parent.width
            spacing: root.theme.gap
            Keys.onEscapePressed: function(e) { if (newName.visible) { newName.text = ""; newName.visible = false; e.accepted = true; } else e.accepted = false; }   // cancels the name row first
            UiText { Layout.alignment: Qt.AlignVCenter; textFormat: Text.PlainText; text: "Series"; color: Commons.Color.popups.text; font.pixelSize: root.theme.caption; font.bold: true }
            Select {
                id: seriesBox
                theme: root.theme
                objectName: "seriesPick"
                accessibleName: "Series"
                enabled: !root.seriesLocked
                Layout.preferredWidth: Math.round(Style.space(240) * root.theme.ts)
                Layout.preferredHeight: root.theme.ctl
                Layout.alignment: Qt.AlignVCenter
                value: root.seriesId
                options: [{ value: "", label: "No series" }].concat(root.seriesList.map(function(s) { return { value: String(s.id), label: String(s.name) }; })).concat([{ value: "__new", label: "New series..." }])
                onChanged: function(v) { if (v === "__new") newName.visible = true; else { newName.visible = false; root.seriesPicked(v); } }
            }
            Input {
                id: newName
                objectName: "seriesName"
                ts: root.theme.ts
                visible: false
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignVCenter
                placeholderText: "Series name"
                onAccepted: { if (text.trim() !== "") root.seriesCreated(text.trim()); text = ""; visible = false; }
            }
            Item { Layout.fillWidth: !newName.visible }
        }

        ErrorText { visible: root.team && root.seriesError !== ""; width: parent.width; textFormat: Text.PlainText; wrapMode: Text.Wrap; text: "Error: " + root.seriesError; color: Commons.Color.popups.text; font.pixelSize: root.theme.caption }

        Column {   // the "/" picker, above the field
            objectName: "recipePicker"
            visible: root.pickerOpen
            width: parent.width
            Repeater {
                model: root.pickerOpen ? root.matches : []
                IconButton {
                    required property var modelData
                    required property int index
                    objectName: "pickEntry" + index
                    ts: root.theme.ts
                    text: modelData.name
                    active: index === root.picked
                    tooltipText: modelData.kind === "catchup" ? "Catch me up on the last minutes" : "Run this recipe on the meeting"
                    onClicked: root.runEntry(modelData)
                }
            }
        }

        RowLayout {   // quick action on the left, meeting options on the right, above the field
            width: parent.width
            IconButton {
                ts: root.theme.ts
                iconText: root.iBulb
                objectName: "quick"
                text: "What should I say?"
                tooltipText: "Ask for a suggested reply to the latest question"
                onClicked: root.quick()
            }
            Item { Layout.fillWidth: true }
            IconButton {
                ts: root.theme.ts
                iconText: String.fromCodePoint(root.optionsOpen ? 0xf0140 : 0xf0142)
                objectName: "meetingOptions"
                text: root.optionsLabel
                tooltipText: "Language" + (root.recording ? ", auto screenshots" : "") + (root.team ? " and series" : "") + " for this meeting"
                Accessible.name: "Meeting options"
                onClicked: root.optionsOpen = !root.optionsOpen
            }
        }

        Rectangle {   // one rounded field: attach and screenshot on the left, send on the right
            width: parent.width
            height: Math.max(field.height, root.theme.ctl) + Style.spacing.xs * 2
            radius: root.theme.radius
            color: Style.controlFill(input.activeFocus, input.hovered, Commons.Color.foreground, Commons.Color.accent)
            border.width: Style.normalBorderWidth
            border.color: Qt.alpha(Commons.Color.popups.border, input.activeFocus ? 1 : 0.5)

            IconButton { id: attach; objectName: "attach"; ts: root.theme.ts; x: Style.spacing.xs; anchors.bottom: parent.bottom; anchors.bottomMargin: Style.spacing.xs; iconText: root.iAttach; tooltipText: "Attach a file"; onClicked: files.open() }
            IconButton { id: shot; objectName: "shot"; ts: root.theme.ts; anchors.left: attach.right; anchors.bottom: attach.bottom; iconText: root.iCamera; tooltipText: "Capture a screenshot region"; onClicked: root.screenshot() }
            IconButton { id: send; objectName: "send"; ts: root.theme.ts; anchors.right: parent.right; anchors.rightMargin: Style.spacing.xs; anchors.bottom: attach.bottom; iconText: root.iSend; active: !root.empty; tooltipText: "Send (Enter)"; onClicked: root.send() }

            ScrollView {
                id: field
                anchors.left: shot.right; anchors.right: send.left
                anchors.verticalCenter: parent.verticalCenter
                height: Math.min(input.implicitHeight, fm.height * 5 + Style.spacing.md * 2)

                TextArea {
                    id: input
                    objectName: "composerInput"
                    Accessible.name: "Ask about the meeting"
                    wrapMode: TextEdit.Wrap
                    placeholderText: "Ask about the meeting \u00b7 F1 shows the keys"
                    color: Commons.Color.popups.text
                    font.family: Style.font.family
                    placeholderTextColor: Qt.alpha(Commons.Color.popups.text, 0.5)
                    font.pixelSize: root.theme.body
                    background: null
                    Keys.onPressed: function(e) { root.fieldKey(e); }
                    onTextChanged: {
                        root.picked = 0;
                        if (text.charAt(0) !== "/") root.pickerDismissed = false;
                        if (text.length > root.bigPaste || text.indexOf("```") >= 0) {
                            root.addChip({ kind: "text", label: text.indexOf("```") >= 0 ? "Code" : "Pasted " + text.length + " chars", text: text });
                            text = "";
                        }
                    }
                }
            }
        }

        ErrorText { objectName: "noteCaption"; visible: root.noteStatus !== ""; width: parent.width; textFormat: Text.PlainText; wrapMode: Text.Wrap; text: root.noteStatus; color: Commons.Color.popups.text; opacity: failed ? 1 : root.theme.dim; font.pixelSize: root.theme.caption }
    }

    FontMetrics { id: fm; font.pixelSize: root.theme.body }

    FileDialog {
        id: files
        onVisibleChanged: root.pickerShown("attach", visible)
        onAccepted: {
            var p = decodeURIComponent(String(selectedFile).replace(/^file:\/\//, ""));
            root.addChip({ kind: "file", label: p.split("/").pop(), path: p });
        }
    }
}
