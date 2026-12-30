pragma ComponentBehavior: Bound
// qmllint disable missing-property
// ^ qs.Commons / qs.Ui expose nested QtObjects (Style.spacing, Color.popups) the linter cannot type
import QtQuick
import qs.Commons
import qs.Commons as Commons

// One side's audio level in the compact view (#159) and the header (#253): a label and the last `bars` samples, newest on
// the right. Muted, paused or stopped draws flat and dim; Reduce motion shows only the current level.
Item {
    id: root

    required property var daemon
    required property var theme
    property string side: "mic"   // "mic" (You) or "system" (Them)
    property int bars: 24
    property bool labelled: true   // the header has the icon instead
    property var history: []

    readonly property bool off: !root.daemon.recording || root.daemon.state.paused === true || root.daemon.state[root.side] === false
    readonly property bool still: Style.reduceMotion || root.daemon.reduceMotion
    readonly property real level: root.off ? 0 : (root.side === "mic" ? root.daemon.micLevel : root.daemon.systemLevel)
    readonly property color tint: root.off ? Qt.alpha(Commons.Color.popups.text, 0.35) : root.side === "mic" ? Commons.Color.accent : Commons.Color.popups.text   // off: flat grey
    readonly property real labelW: root.labelled ? root.theme.caption * 3 : 0

    objectName: "meter_" + root.side
    opacity: root.off ? root.theme.dim : 1
    onStillChanged: if (root.still) root.history = []
    onVisibleChanged: if (!root.visible) root.history = []   // back in compact later: no stale waveform

    Connections {
        target: root.daemon
        function onLevels(mic, system) {
            if (root.still || !root.visible || !root.daemon.recording) return;
            var next = root.history.concat([root.off ? 0 : (root.side === "mic" ? mic : system)]);
            root.history = next.length > root.bars ? next.slice(next.length - root.bars) : next;
        }
        function onRecordingChanged() { root.history = []; }   // every start and stop, muted or paused included
    }

    UiText {
        visible: root.labelled
        width: root.labelW; height: root.height
        verticalAlignment: Text.AlignVCenter
        textFormat: Text.PlainText
        text: root.side === "mic" ? "You" : "Them"
        color: Commons.Color.popups.text; opacity: root.theme.dim; font.pixelSize: root.theme.caption
    }
    Item {
        id: barArea
        x: root.labelW; width: Math.max(0, root.width - root.labelW); height: root.height
        Repeater {
            model: root.still ? 0 : root.bars
            Rectangle {
                required property int index
                // Samples fill from the right; a slot with no sample yet sits on the floor.
                readonly property int at: root.history.length - root.bars + index
                // Off (muted, paused) is flat at once: a pause sends no more samples to push zeros in.
                readonly property real value: !root.off && at >= 0 ? Number(root.history[at]) || 0 : 0
                objectName: "bar" + index
                x: index * barArea.width / root.bars
                width: Math.max(1, barArea.width / root.bars - 1)
                height: Math.max(2, value * barArea.height)
                y: barArea.height - height
                radius: 1
                color: root.tint
            }
        }
        Rectangle {
            objectName: "levelBar"
            visible: root.still
            width: Math.max(2, root.level * barArea.width)
            height: Math.max(2, barArea.height * 0.4)
            anchors.verticalCenter: parent.verticalCenter
            radius: height / 2
            color: root.tint
        }
    }
}
