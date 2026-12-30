// qmllint disable missing-property
// ^ qs.Commons exposes nested QtObjects (Color.popups) the linter cannot type
import QtQuick
import qs.Commons as Commons

// A line that can report an error: a red alert sign in front, words in the normal text colour, because a theme's red
// does not always read at 4.5:1. Rec picks a red that reads at 3:1 on `surface`, the fill the line stands on.
UiText {
    id: root
    property bool failed: root.text.indexOf("Error: ") === 0   // set it where a failure has other words, or other text may start like this
    // A dimmed line dims its sign too, so give it full opacity while `failed`.
    property color surface: Commons.Color.popups.background
    leftPadding: root.failed ? sign.implicitWidth + sign.implicitWidth / 3 : 0
    Rec { id: rec; background: root.surface }
    UiText {
        id: sign
        objectName: "errorMark"
        visible: root.failed
        textFormat: Text.PlainText
        text: String.fromCodePoint(0xf0028)   // alert-circle
        color: rec.red
        font.pixelSize: root.font.pixelSize
        Accessible.ignored: true   // the words say "Error"
    }
}
