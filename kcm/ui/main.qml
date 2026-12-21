import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kcmutils as KCM
import org.kde.kirigami as Kirigami

KCM.SimpleKCM {
    id: root
    implicitWidth: Kirigami.Units.gridUnit * 40
    implicitHeight: Kirigami.Units.gridUnit * 32

    property var info: ({ cameras: [] })
    property string operation: ""
    property string tested: ""
    property string notice: ""
    property string error: ""
    property bool faceEnabled: false
    property bool loaded: false
    property string preview: ""
    property int accepted: 0
    readonly property int step: !info.present ? 1 : tested || active ? 3 : 2
    readonly property bool busy: operation !== ""
    readonly property bool scanning: operation === "enroll" || operation === "verify"
    readonly property bool active: faceEnabled && !!info.approved && !!info.installed
    readonly property bool ready: rgb.currentIndex >= 0 && ir.currentIndex >= 0
                                  && rgb.currentValue !== ir.currentValue

    function start(action, args = []) {
        if (busy) return
        operation = action
        if (action !== "state") {
            error = ""
            notice = ""
        }
        if (action === "verify" || action === "enroll") tested = ""
        kcm.run([action].concat(args))
    }

    function refresh() {
        faceEnabled = kcm.faceEnabled()
        start("state")
    }

    function setEnabled(value) {
        error = ""
        if (!kcm.setFaceEnabled(value)) {
            error = "Die Einstellung für den Sperrbildschirm konnte nicht gespeichert werden."
            return
        }
        faceEnabled = value
        notice = value ? "Gesichtsentsperrung aktiviert. Falls die Auswahl fehlt, melde dich erneut an."
                       : "Gesichtsentsperrung deaktiviert."
    }

    function complete(data, failure) {
        const action = operation
        operation = ""
        preview = ""
        accepted = 0
        if (failure) {
            notice = ""
            error = failure
            return
        }
        if (action === "state") {
            if (!data.cameras) {
                error = "Ungültige Antwort vom Einrichtungsprogramm."
                return
            }
            info = data
            loaded = true
            return
        }
        if (action === "verify") {
            tested = data.tested || ""
            if (!tested) {
                error = "Die Bestätigung für das getestete Profil fehlt."
                return
            }
            notice = "Gesicht und Kopfbewegung mit beiden Kameras bestätigt."
            return
        }
        if (action === "activate" || (action === "remove" && faceEnabled && info.installed)) {
            setEnabled(action === "activate")
            if (error && action === "activate") return
        }
        if (action === "enroll") notice = "Profil gespeichert. Teste jetzt die Entsperrung."
        if (action === "remove") notice = "Profil und Freigabe entfernt."
        tested = ""
        refresh()
    }

    Component.onCompleted: refresh()

    Connections {
        target: kcm
        function onFrame(count, source) {
            if (root.scanning) {
                root.accepted = count
                root.preview = source
            }
        }
        function onInstruction(message) { root.notice = message }
        function onCompleted(data, error) { root.complete(data, error) }
    }

    component Hint: Controls.Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        color: Kirigami.Theme.textColor
        opacity: 0.8
    }

    component CameraPicker: Controls.ComboBox {
        id: combo
        required property string roleName
        Layout.fillWidth: true
        Layout.minimumWidth: 0
        textRole: "label"
        valueRole: "index"
        model: root.info.cameras.filter(c => c.role === roleName)
        displayText: count ? currentText : "Keine passende Kamera"
        enabled: !root.busy && count > 0
        contentItem: Controls.Label {
            text: combo.displayText
            textFormat: Text.PlainText
            elide: Text.ElideRight
            verticalAlignment: Text.AlignVCenter
            leftPadding: Kirigami.Units.smallSpacing
        }
        delegate: Controls.ItemDelegate {
            required property var modelData
            required property int index
            width: ListView.view ? ListView.view.width : implicitWidth
            contentItem: Controls.Label {
                text: modelData.label
                textFormat: Text.PlainText
                elide: Text.ElideRight
            }
            highlighted: combo.highlightedIndex === index
        }
    }

    ColumnLayout {
        ColumnLayout {
            Layout.alignment: Qt.AlignHCenter
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 34
            Layout.margins: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.largeSpacing

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.largeSpacing
                Kirigami.Icon {
                    source: "edit-image-face-detect"
                    fallback: "edit-image-face-detect-symbolic"
                    isMask: true
                    color: root.active ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.highlightColor
                    implicitWidth: Kirigami.Units.iconSizes.large
                    implicitHeight: implicitWidth
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Kirigami.Heading {
                        level: 2
                        Layout.fillWidth: true
                        wrapMode: Text.Wrap
                        text: !root.loaded ? "Einrichtung laden …" : root.active ? "Gesichtsentsperrung aktiv"
                              : root.info.present ? "Gesichtsentsperrung inaktiv" : "Gesicht einrichten"
                    }
                    Hint {
                        text: root.active ? "Du kannst den Bildschirm weiterhin mit deinem Passwort entsperren."
                                          : "Zum Entsperren müssen RGB- und Infrarotkamera dein Gesicht gleichzeitig erkennen."
                    }
                }
            }

            Controls.ProgressBar {
                visible: root.loaded && !root.active && !root.info.problem
                Layout.fillWidth: true
                from: 0
                to: 3
                value: root.step
                Accessible.name: "Schritt " + root.step + " von 3"
            }

            ColumnLayout {
                visible: !root.scanning
                Layout.fillWidth: true
                spacing: Kirigami.Units.largeSpacing
                Kirigami.Separator {
                    Layout.fillWidth: true
                    Layout.topMargin: Kirigami.Units.largeSpacing
                    Layout.bottomMargin: Kirigami.Units.largeSpacing
                }

                RowLayout {
                    Layout.fillWidth: true
                    Kirigami.Heading {
                        level: 3
                        Layout.fillWidth: true
                        text: root.info.present ? "Kameras" : "1 von 3 · Kameras auswählen"
                    }
                    Controls.ToolButton {
                        text: "Aktualisieren"
                        icon.name: "view-refresh"
                        enabled: !root.busy
                        onClicked: {
                            root.notice = ""
                            root.error = ""
                            root.tested = ""
                            root.refresh()
                        }
                    }
                }

                GridLayout {
                    Layout.fillWidth: true
                    columns: width < Kirigami.Units.gridUnit * 22 ? 1 : 2
                    columnSpacing: Kirigami.Units.largeSpacing
                    visible: root.loaded && !root.info.problem
                    Controls.Label { text: "Farbe (RGB)" }
                    CameraPicker {
                        id: rgb
                        roleName: "RGB"
                        Accessible.name: "Farbkamera"
                        visible: !root.info.present
                    }
                    Controls.Label {
                        visible: !!root.info.devices
                        Layout.fillWidth: true
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        text: visible ? root.info.devices.rgb.card + " · /dev/video" + root.info.devices.rgb.index : ""
                    }
                    Controls.Label { text: "Infrarot (IR)" }
                    CameraPicker {
                        id: ir
                        roleName: "IR"
                        Accessible.name: "Infrarotkamera"
                        visible: !root.info.present
                    }
                    Controls.Label {
                        visible: !!root.info.devices
                        Layout.fillWidth: true
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        text: visible ? root.info.devices.ir.card + " · /dev/video" + root.info.devices.ir.index : ""
                    }
                }

                Hint {
                    visible: root.loaded && !root.info.present
                    text: "Prüfe, ob das zweite Gerät tatsächlich eine IR-Kamera ist. Das Graustufenformat allein belegt das nicht."
                }

                Kirigami.InlineMessage {
                    Layout.fillWidth: true
                    visible: root.loaded && (!!root.info.problem || !!root.info.conflict || (!root.info.present && !root.ready))
                    type: Kirigami.MessageType.Warning
                    text: root.info.problem || root.info.conflict ||
                          (rgb.count && ir.count ? "Wähle zwei verschiedene Geräte aus."
                           : "Zwei Kameras mit passenden Formaten und Zugriffsrechten sind erforderlich. Prüfe die Geräte und klicke auf „Aktualisieren“.")
                }

                Kirigami.Separator {
                    Layout.fillWidth: true
                    Layout.topMargin: Kirigami.Units.largeSpacing
                    Layout.bottomMargin: Kirigami.Units.largeSpacing
                }

            }
            Kirigami.Heading {
                level: 3
                text: root.active ? "Gesichtsprofil" : root.step === 1 ? "Gesicht aufnehmen"
                      : root.step === 2 ? "2 von 3 · Erkennung testen" : "3 von 3 · Freigabe bestätigen"
            }
            Image {
                visible: root.scanning && source.toString() !== ""
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredHeight: Kirigami.Units.gridUnit * 11
                Layout.preferredWidth: Kirigami.Units.gridUnit * 16
                source: root.preview
                fillMode: Image.PreserveAspectFit
                mirror: true
                cache: false
                Accessible.name: "Live-Vorschau der Farbkamera"
            }
            Controls.ProgressBar {
                Layout.fillWidth: true
                visible: root.operation === "enroll"
                from: 0
                to: 5
                value: root.accepted
                Accessible.name: root.accepted + " von 5 Bildpaaren erfasst"
            }
            Hint {
                visible: !root.scanning
                text: root.info.orphan ? "Eine frühere Freigabe ist noch vorhanden. Widerrufe sie vor der Neuaufnahme."
                      : !root.info.present ? "Schau allein in beide Kameras und folge den Hinweisen. Gespeichert werden nur Merkmale und Gerätekennungen, keine Bilder."
                      : root.active ? "Um die Kameras zu wechseln, lösche das Profil und richte es erneut ein."
                      : "Teste die Erkennung vor der Aktivierung. Drehe den Kopf erst, wenn du dazu aufgefordert wirst."
            }

            RowLayout {
                visible: root.busy && root.operation !== "state"
                Layout.fillWidth: true
                Controls.BusyIndicator {
                    running: parent.visible
                    implicitWidth: Kirigami.Units.iconSizes.medium
                    implicitHeight: implicitWidth
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    font.bold: true
                    textFormat: Text.PlainText
                    text: root.notice || (root.scanning ? "Kameras starten …" : "Freigabe wird geprüft …")
                }
                Controls.Button {
                    visible: root.scanning
                    text: "Abbrechen"
                    onClicked: kcm.cancel()
                }
            }
            Kirigami.InlineMessage {
                Layout.fillWidth: true
                visible: !root.busy && (root.notice !== "" || root.error !== "")
                type: root.error ? Kirigami.MessageType.Error : Kirigami.MessageType.Positive
                text: root.error || root.notice
            }

            Flow {
                visible: root.loaded && !root.scanning
                enabled: !root.busy
                spacing: Kirigami.Units.largeSpacing
                Layout.fillWidth: true
                Layout.preferredHeight: childrenRect.height
                Controls.Button {
                    visible: !root.info.present
                    enabled: root.ready && !root.info.orphan
                    text: "Gesicht aufnehmen"
                    icon.name: "camera-photo"
                    highlighted: true
                    onClicked: root.start("enroll", [String(rgb.currentValue), String(ir.currentValue)])
                }
                Controls.Button {
                    visible: !!root.info.devices
                    text: "Erkennung testen"
                    icon.name: "media-playback-start"
                    highlighted: !root.active && !root.tested
                    onClicked: root.start("verify")
                }
                Controls.Button {
                    visible: !!root.info.devices && !root.active && !root.info.conflict
                    enabled: root.tested !== ""
                    highlighted: enabled
                    text: "Aktivieren …"
                    icon.name: "object-unlocked"
                    onClicked: activateDialog.open()
                }
                Controls.Button {
                    visible: root.faceEnabled && !!root.info.installed
                    text: "Deaktivieren"
                    icon.name: "object-locked"
                    onClicked: root.setEnabled(false)
                }
                Controls.Button {
                    visible: !!root.info.present || !!root.info.orphan
                    text: root.info.orphan ? "Freigabe widerrufen …" : "Profil löschen …"
                    icon.name: "edit-delete"
                    onClicked: removeDialog.open()
                }
            }
            Controls.CheckBox {
                visible: root.active && !root.scanning
                enabled: !root.busy
                text: "Beim Aufwecken automatisch nach meinem Gesicht suchen"
                checked: kcm.automatic()
                onToggled: {
                    if (!kcm.setAutomatic(checked)) {
                        checked = kcm.automatic()
                        root.error = "Die automatische Erkennung konnte nicht gespeichert werden."
                    }
                }
            }
            Hint {
                visible: root.info.extraScopes && root.info.extraScopes.length > 0 && !root.scanning
                text: "Zusätzliche Freigaben bleiben bei „Deaktivieren“ aktiv: "
                      + (root.info.extraScopes || []).join(", ")
                      + ". Zum Widerrufen „Profil löschen …“ verwenden."
            }
            Hint {
                visible: root.active && !root.scanning
                text: "Benötigt die Plasma-Erweiterung für parallele Anmeldung. Ohne Erweiterung wählst du am Sperrbildschirm „Gesicht“."
            }
            Hint {
                Layout.topMargin: Kirigami.Units.largeSpacing
                text: "Experimentell · Die Kopfbewegung bietet keinen verlässlichen Schutz vor manipulierten Videos."
            }
        }
    }

    Kirigami.PromptDialog {
        id: activateDialog
        title: "Gesichtsentsperrung aktivieren?"
        subtitle: "Benötigt KScreenLocker mit separater Gesichtsanmeldung (kde-face, z. B. Plasma 6.8). " +
                  (root.tested ? "Profil-Fingerabdruck: " + root.tested.slice(0, 8) + ". " : "") +
                  (root.info.installed ? "" : "Der PAM-Dienst kde-face wird systemweit hinzugefügt. ") +
                  "Der Systemdienst erhält eine geschützte Kopie deines geprüften Profils, falls er eingerichtet ist. Die Passwortanmeldung bleibt verfügbar."
        standardButtons: Kirigami.Dialog.Ok | Kirigami.Dialog.Cancel
        onAccepted: root.start("activate", [root.tested])
    }

    Kirigami.PromptDialog {
        id: removeDialog
        title: "Gesichtsprofil löschen?"
        subtitle: "Die gespeicherten Gesichtsmerkmale und die Freigabe werden entfernt. Zum erneuten Einrichten brauchst du beide Kameras."
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: "Profil löschen"
                icon.name: "edit-delete"
                onTriggered: {
                    removeDialog.close()
                    root.start("remove")
                }
            }
        ]
    }
}
