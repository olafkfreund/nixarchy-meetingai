import QtQuick
import Quickshell

// Drives the overlay through the README pictures for tests/showcase.sh. "SHOT name" says a state is ready;
// it stays up for at least 1.5 s, so the script has time to take the picture.
ShellRoot {
    Overlay {
        id: overlay
        Component.onCompleted: overlay.open("{}")
    }
    component At: Timer {
        required property int ms
        interval: ms
        running: true
    }
    At { ms: 2000; onTriggered: console.log("SHOT start") }
    At { ms: 9000; onTriggered: console.log("SHOT items") }
    At { ms: 10500; onTriggered: overlay.submit("What should I say?", []) }
    At { ms: 17500; onTriggered: console.log("SHOT live-answer") }
    At { ms: 21000; onTriggered: overlay.showMeeting("1") }
    At { ms: 23500; onTriggered: console.log("SHOT notes") }
    At { ms: 25500; onTriggered: overlay.openModelPicker() }
    At { ms: 28000; onTriggered: console.log("SHOT settings") }
    At { ms: 30000; onTriggered: { overlay.library = false; overlay.setCompact(true); } }
    At { ms: 32500; onTriggered: console.log("SHOT compact") }
    At { ms: 36000; onTriggered: Qt.quit() }
}
