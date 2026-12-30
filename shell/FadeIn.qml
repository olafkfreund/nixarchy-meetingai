// qmllint disable missing-property
// ^ qs.Commons exposes nested QtObjects the linter cannot type
import QtQuick
import qs.Commons

// Fades `target` in when it opens (#255): only its opacity, so nothing changes its place.
NumberAnimation {
    id: root
    required property var daemon
    readonly property bool still: Style.reduceMotion || root.daemon.reduceMotion   // the desktop's setting or ours
    function play() {
        root.stop();
        if (root.still) root.target.opacity = 1;
        else root.start();
    }
    property: "opacity"; from: 0; to: 1; duration: 120
}
