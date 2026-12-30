import QtQuick
import Quickshell
import "geometry.js" as Geo

// For tests/smoke.sh --voice: room rows (transcript.get, transcript.relabel, transcript.final)
// and the voice controls in Settings (status, sentence, Record my voice, Record again, Pause check, Delete).
ShellRoot {
    function search(it) {   // the Library's search field
        if (it.objectName === "search") return it;
        for (const kid of Array.from(it.children || [])) { const f = kid.visible ? search(kid) : null; if (f) return f; }
        return null;
    }
    Overlay {
        id: overlay
        Component.onCompleted: overlay.open("{}")
    }
    Timer { interval: 1500; running: true; onTriggered: { Geo.dump(overlay.geometryRoot(), overlay.ctl, "transcript", overlay.winW, overlay.winH); console.log("VOICE1 " + overlay.dropDump()); } }
    Timer { interval: 2000; running: true; onTriggered: { overlay.showLibrary("settings"); search(overlay.geometryRoot()).text = "owner voice"; } }   // its group stands further down (#255)
    Timer { interval: 2500; running: true; onTriggered: { Geo.dump(overlay.geometryRoot(), overlay.ctl, "before-enroll", overlay.winW, overlay.winH); overlay.voiceHook("enroll"); } }
    Timer { interval: 2650; running: true; onTriggered: console.log("VOICE2 " + overlay.dropDump()) }
    Timer { interval: 3500; running: true; onTriggered: { Geo.dump(overlay.geometryRoot(), overlay.ctl, "enrolled", overlay.winW, overlay.winH); console.log("VOICE3 " + overlay.dropDump()); overlay.voiceHook("pause"); } }
    Timer { interval: 4200; running: true; onTriggered: { Geo.dump(overlay.geometryRoot(), overlay.ctl, "paused", overlay.winW, overlay.winH); console.log("VOICE4 " + overlay.dropDump()); overlay.voiceHook("delete"); } }
    Timer { interval: 5000; running: true; onTriggered: console.log("VOICE5 " + overlay.dropDump()) }
}
