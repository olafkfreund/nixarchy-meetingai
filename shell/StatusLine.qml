pragma ComponentBehavior: Bound
// qmllint disable missing-property
// ^ qs.Commons exposes nested QtObjects (Style.spacing, Color.popups) the linter cannot type
import QtQuick
import qs.Commons
import qs.Commons as Commons

// The last line of the full view (#254): what the app is doing, the recording time, the model, and the keys that work now.
// Too little room drops the keys from the left, then shortens the model. The state is never cut.
Item {
    id: root

    required property var theme
    required property string status
    required property string elapsed   // "" when nothing is recorded
    required property string model
    required property int digits       // how many suggestions a digit key sends now
    required property bool listening   // the overlay gets the keys
    readonly property bool failed: root.status === "Failed" || root.status === "Not connected"
    readonly property var keys: !root.listening ? [] : (root.digits > 0 ? [{ key: root.digits === 1 ? "1" : "1-" + root.digits, does: "ask next" }] : []).concat([{ key: "Esc", does: "close" }, { key: "F1", does: "all keys" }])
    readonly property real gap: Style.space(16)

    implicitHeight: word.implicitHeight

    component Part: UiText { textFormat: Text.PlainText; color: Commons.Color.popups.text; font.pixelSize: root.theme.caption }

    ErrorText {
        id: word
        objectName: "statusState"
        failed: root.failed
        textFormat: Text.PlainText
        text: root.status
        color: Commons.Color.popups.text
        font.pixelSize: root.theme.caption
        font.bold: true
    }
    Part { id: clock; objectName: "statusTime"; visible: text !== ""; x: word.width + root.gap; text: root.elapsed }
    Part {
        id: who
        objectName: "statusModel"
        visible: text !== "" && width > 0
        x: clock.visible ? clock.x + clock.width + root.gap : clock.x
        width: Math.max(0, Math.min(Math.ceil(implicitWidth), root.width - x))
        elide: Text.ElideRight
        mayCut: true
        text: root.model
        opacity: root.theme.dim
    }
    readonly property real room: root.width - (who.text !== "" ? who.x + Math.ceil(who.implicitWidth) : clock.visible ? clock.x + clock.width : word.width)
    Row {
        id: keyRow
        objectName: "statusKeys"
        anchors.right: parent.right
        spacing: root.gap
        Repeater {
            id: rep
            model: root.keys
            Part {
                id: hint
                required property var modelData
                required property int index
                objectName: "statusKey"
                // this key and all to its right must fit
                visible: root.room >= (digit.advanceWidth * root.keys.slice(hint.index).map(function(k) { return k.key.length + k.does.length + 1; }).reduce(function(a, b) { return a + b; }, 0) + root.gap * (root.keys.length - hint.index))
                text: hint.modelData.key + " " + hint.modelData.does
                opacity: root.theme.dim
            }
        }
    }
    TextMetrics { id: digit; font.family: Style.font.family; font.pixelSize: root.theme.caption; text: "0" }
}
