import QtQuick
import Quickshell

// For tests/keys.sh: the overlay in interviewer mode with the Candidate tab open; Tab is
// stepped through the focus chain and every stop is logged as "KEY <n> <item>".
ShellRoot {
    id: root
    property int n: 0
    Overlay {
        id: overlay
        Component.onCompleted: overlay.open("{}")
    }
    Timer { interval: 2500; running: true; onTriggered: console.log("KEY open " + overlay.focusProbe(false)) }   // the composer has the focus on open
    Timer { interval: 2700; running: true; onTriggered: { overlay.focusStart(); for (var i = 0; i < 30; i++) console.log("KEY main " + overlay.focusProbe(true)); } }   // the meeting view's own stops
    Timer { interval: 3000; running: true; onTriggered: overlay.showLibrary("candidate") }
    Timer {
        interval: 120; repeat: true; running: false
        id: stepper
        onTriggered: { root.n++; console.log("KEY " + root.n + " " + overlay.focusProbe(true)); if (root.n >= 150) stepper.stop(); }
    }
    Timer { interval: 5000; running: true; onTriggered: { overlay.focusStart(); stepper.start(); } }
    // #138: Ctrl+. in the full view switches to compact, which takes no keyboard focus.
    Timer { interval: 23500; running: true; onTriggered: { var before = overlay.compact; overlay.ctrlKey(Qt.Key_Period); console.log("KEY compact " + JSON.stringify({ before: before, after: overlay.compact, noFocus: overlay.compactDump().noFocus })); } }
}
