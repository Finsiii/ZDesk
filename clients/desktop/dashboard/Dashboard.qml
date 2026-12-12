import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

ApplicationWindow {
    id: window
    visible: true
    width: 1100
    height: 762
    minimumWidth: 750
    minimumHeight: 620
    title: qsTr("ZDesk")
    color: "#10151d"

    property int page: 0
    readonly property color surface: "#181f2a"
    readonly property color edge: "#293545"
    readonly property color ink: "#f1f5fb"
    readonly property color secondary: "#a6b5c7"
    readonly property color accent: "#82e0bf"
    readonly property color attention: "#ffb3a9"
    readonly property bool online: host.state === "online"
    readonly property bool offline: host.state === "offline"

    palette.window: window.color
    palette.windowText: ink
    palette.text: ink
    palette.base: surface
    palette.button: surface
    palette.buttonText: ink
    palette.highlight: accent
    palette.highlightedText: "#10231c"

    onVisibleChanged: host.setVisible(visible)
    Component.onCompleted: host.setVisible(visible)
    Connections {
        target: host
        function onChanged() {
            if (host.qr.length > 0 && !pairingDialog.opened)
                pairingDialog.open()
            else if (host.qr.length === 0 && pairingDialog.opened)
                pairingDialog.close()
        }
    }

    component Glyph: Canvas {
        id: glyph
        property string name
        property color tint: window.secondary
        implicitWidth: 20
        implicitHeight: 20
        onTintChanged: requestPaint()
        onNameChanged: requestPaint()
        onPaint: {
            const c = getContext("2d")
            c.reset()
            c.scale(width / 24, height / 24)
            c.strokeStyle = tint
            c.fillStyle = tint
            c.lineWidth = 1.65
            c.lineCap = "round"
            c.lineJoin = "round"
            c.beginPath()
            if (name === "host" || name === "outgoing") {
                c.roundedRect(3, 4, 18, 13, 2, 2)
                c.moveTo(12, 17); c.lineTo(12, 21)
                c.moveTo(8, 21); c.lineTo(16, 21)
                if (name === "outgoing") {
                    c.moveTo(9, 12); c.lineTo(14, 8)
                    c.moveTo(11, 8); c.lineTo(14, 8); c.lineTo(14, 11)
                }
            } else if (name === "devices") {
                c.roundedRect(2, 4, 13, 11, 2, 2)
                c.moveTo(8, 15); c.lineTo(8, 19)
                c.moveTo(5, 19); c.lineTo(11, 19)
                c.roundedRect(16, 9, 6, 11, 1, 1)
            } else if (name === "network") {
                c.moveTo(6, 7); c.lineTo(18, 7)
                c.moveTo(6, 7); c.lineTo(12, 18); c.lineTo(18, 7)
            } else if (name === "qr") {
                c.rect(3, 3, 6, 6); c.rect(15, 3, 6, 6); c.rect(3, 15, 6, 6)
                c.moveTo(15, 14); c.lineTo(15, 21); c.lineTo(21, 21)
                c.moveTo(18, 15); c.lineTo(21, 15); c.lineTo(21, 18)
            } else if (name === "refresh") {
                c.arc(12, 12, 7, -.65, 5.0)
                c.moveTo(19, 3); c.lineTo(19, 8); c.lineTo(14, 8)
            }
            c.stroke()
            if (name === "network") {
                for (const p of [[6, 7], [18, 7], [12, 18]]) {
                    c.beginPath(); c.arc(p[0], p[1], 2.8, 0, 2 * Math.PI); c.fill()
                }
            }
        }
    }

    component Heading: Label {
        color: window.ink
        font.pixelSize: 18
        font.weight: Font.DemiBold
        wrapMode: Text.WordWrap
    }

    component Body: Label {
        color: window.secondary
        font.pixelSize: 13
        wrapMode: Text.WordWrap
        lineHeight: 1.28
    }

    component Panel: Rectangle {
        color: window.surface
        border.color: window.edge
        radius: 16
        Layout.fillWidth: true
    }

    component Action: Button {
        id: action
        property string kind: "quiet"
        property string iconName: ""
        implicitHeight: 40
        implicitWidth: label.implicitWidth + (iconName.length ? 58 : 34)
        padding: 9
        font.pixelSize: 13
        font.weight: Font.DemiBold
        hoverEnabled: true
        contentItem: RowLayout {
            spacing: 8
            Item { Layout.fillWidth: true }
            Glyph {
                visible: action.iconName.length > 0
                name: action.iconName
                tint: label.color
                Layout.preferredWidth: 16
                Layout.preferredHeight: 16
            }
            Label {
                id: label
                text: action.text
                font: action.font
                color: action.kind === "primary" ? "#10271f" : window.ink
                elide: Text.ElideRight
            }
            Item { Layout.fillWidth: true }
        }
        background: Rectangle {
            radius: 9
            color: action.kind === "primary"
                ? (action.down ? "#6bc6a5" : action.hovered ? "#a0ecd1" : window.accent)
                : (action.down ? "#2a3748" : action.hovered ? "#263242" : "#202a38")
            border.color: action.activeFocus ? window.accent : action.kind === "primary" ? color : "#344459"
            border.width: action.activeFocus ? 2 : 1
            opacity: action.enabled ? 1 : 0.42
        }
    }

    component Nav: Button {
        id: nav
        required property string symbol
        required property int index
        Layout.fillWidth: true
        implicitHeight: 45
        hoverEnabled: true
        checkable: true
        checked: window.page === index
        onClicked: window.page = index
        contentItem: RowLayout {
            spacing: 11
            Glyph { name: nav.symbol; tint: nav.checked ? window.accent : window.secondary }
            Label {
                text: nav.text
                color: nav.checked ? window.ink : window.secondary
                font.pixelSize: 13
                font.weight: nav.checked ? Font.DemiBold : Font.Medium
                Layout.fillWidth: true
            }
        }
        background: Rectangle {
            radius: 9
            color: nav.checked ? "#253142" : nav.hovered ? "#202a38" : "transparent"
            border.color: nav.activeFocus ? window.accent : nav.checked ? "#344459" : "transparent"
        }
        leftPadding: 13
    }

    component Option: CheckBox {
        font.pixelSize: 13
        palette.windowText: window.ink
        palette.text: window.ink
        palette.highlight: window.accent
        palette.highlightedText: "#10271f"
        spacing: 9
    }

    component Choice: ComboBox {
        id: choice
        implicitHeight: 41
        font.pixelSize: 13
        palette.buttonText: window.ink
        palette.window: window.surface
        palette.text: window.ink
        palette.highlight: "#30435a"
        background: Rectangle {
            radius: 9
            color: "#202a38"
            border.color: choice.activeFocus ? window.accent : "#344459"
            opacity: choice.enabled ? 1 : 0.6
        }
    }

    RowLayout {
        anchors.fill: parent
        spacing: 0

        Rectangle {
            color: "#151c26"
            Layout.preferredWidth: window.width < 880 ? 171 : 210
            Layout.fillHeight: true

            Rectangle { width: 1; height: parent.height; anchors.right: parent.right; color: window.edge }

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: 17
                spacing: 7

                RowLayout {
                    Layout.topMargin: 12
                    Layout.bottomMargin: 26
                    spacing: 11
                    Rectangle {
                        Layout.preferredWidth: 35
                        Layout.preferredHeight: 35
                        radius: 10
                        color: window.accent
                        Glyph { anchors.centerIn: parent; name: "host"; tint: "#113126" }
                    }
                    Heading { text: "ZDesk"; font.pixelSize: 22 }
                }

                Nav { index: 0; text: qsTr("This computer"); symbol: "host" }
                Nav { index: 1; text: qsTr("Devices"); symbol: "devices" }
                Nav { index: 2; text: qsTr("Tailscale"); symbol: "network" }

                Item { Layout.fillHeight: true }
                Rectangle { Layout.fillWidth: true; height: 1; color: window.edge }
                RowLayout {
                    Layout.topMargin: 7
                    Layout.bottomMargin: 3
                    spacing: 8
                    Rectangle {
                        width: 8; height: 8; radius: 4
                        color: window.online ? window.accent : "#728499"
                    }
                    Body {
                        text: window.online ? qsTr("Host online") : window.offline ? qsTr("Host offline") : qsTr("Host busy")
                        color: window.secondary
                    }
                }
            }
        }

        ScrollView {
            id: scroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentWidth: availableWidth
            ScrollBar.horizontal.policy: ScrollBar.AlwaysOff

            Item {
                implicitWidth: scroll.availableWidth
                implicitHeight: content.implicitHeight + 58

                ColumnLayout {
                    id: content
                    width: Math.min(parent.width - 54, 1010)
                    anchors.horizontalCenter: parent.horizontalCenter
                    y: 27
                    spacing: 17

                    RowLayout {
                        Layout.fillWidth: true
                        Layout.bottomMargin: 4
                        spacing: 13
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 3
                            Heading {
                                text: window.page === 0 ? qsTr("This computer") : window.page === 1 ? qsTr("Devices") : qsTr("Tailscale")
                                font.pixelSize: 34
                            }
                            Body {
                                text: window.page === 0 ? qsTr("Manage access to your Linux desktop.")
                                    : window.page === 1 ? qsTr("Connect to a computer or check who can access this one.")
                                    : qsTr("Use your tailnet to connect across networks.")
                                Layout.fillWidth: true
                            }
                        }
                        Action {
                            visible: window.page === 0
                            text: qsTr("Refresh")
                            iconName: "refresh"
                            onClicked: host.refresh()
                        }
                    }

                    Panel {
                        visible: host.message.length > 0
                        color: host.failed ? "#33262e" : "#1a2f31"
                        border.color: host.failed ? "#65454e" : "#315052"
                        implicitHeight: statusText.implicitHeight + 20
                        Body {
                            id: statusText
                            anchors.verticalCenter: parent.verticalCenter
                            x: 14
                            width: parent.width - 28
                            text: host.message
                            color: host.failed ? window.attention : "#bce8d7"
                            Accessible.role: Accessible.AlertMessage
                        }
                    }

                    ColumnLayout {
                        visible: window.page === 0
                        Layout.fillWidth: true
                        spacing: 17

                        Panel {
                            implicitHeight: hostStatus.implicitHeight + 34
                            ColumnLayout {
                                id: hostStatus
                                anchors.left: parent.left
                                anchors.right: parent.right
                                anchors.margins: 18
                                y: 16
                                spacing: 14

                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: 12
                                    Rectangle {
                                        Layout.preferredWidth: 44
                                        Layout.preferredHeight: 44
                                        radius: 10
                                        color: window.online ? "#213d38" : "#273243"
                                        Glyph { anchors.centerIn: parent; name: "host"; tint: window.online ? window.accent : window.secondary }
                                    }
                                    ColumnLayout {
                                        spacing: 2
                                        Layout.fillWidth: true
                                        Heading {
                                            text: window.online ? qsTr("Host running") : window.offline ? qsTr("Host stopped")
                                                : host.state === "starting" ? qsTr("Starting host…") : qsTr("Stopping host…")
                                        }
                                        Body {
                                            Layout.fillWidth: true
                                            text: window.online
                                                ? (host.address + (host.inUse ? qsTr("  ·  Session in progress") : qsTr("  ·  Ready for a connection")))
                                                : qsTr("Start the host to connect from your phone.")
                                        }
                                    }
                                    Action {
                                        text: window.online ? qsTr("Stop host") : qsTr("Start host")
                                        kind: window.online ? "quiet" : "primary"
                                        enabled: (window.online || window.offline) && !host.loginBusy
                                        onClicked: window.online ? stopDialog.open() : host.start()
                                    }
                                }

                                Rectangle { height: 1; color: window.edge; Layout.fillWidth: true }
                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: 16
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 5
                                        Body { text: qsTr("Connection"); color: window.ink }
                                        Choice {
                                            id: transport
                                            Layout.fillWidth: true
                                            enabled: window.offline
                                            model: [qsTr("Local network"), qsTr("Tailscale")]
                                            currentIndex: host.transport === "tailnet" ? 1 : 0
                                            onActivated: index => host.setTransport(index === 1 ? "tailnet" : "lan")
                                            Accessible.name: qsTr("Host connection")
                                        }
                                    }
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 5
                                        Body { text: qsTr("Files access"); color: window.ink }
                                        Choice {
                                            Layout.fillWidth: true
                                            enabled: window.offline
                                            model: [qsTr("ZDesk-Share · read only"), qsTr("Linux filesystem · read only")]
                                            currentIndex: host.scope === "system" ? 1 : 0
                                            onActivated: index => host.setScope(index === 1 ? "system" : "share")
                                            Accessible.name: qsTr("File access scope")
                                        }
                                    }
                                }
                                Body {
                                    visible: window.online && host.fileRoot.length > 0
                                    Layout.fillWidth: true
                                    text: qsTr("Active file root  %1").arg(host.fileRoot)
                                }
                            }
                        }

                        Panel {
                            implicitHeight: Math.max(pairControls.implicitHeight, qrTile.implicitHeight) + 34
                            RowLayout {
                                anchors.left: parent.left
                                anchors.right: parent.right
                                anchors.margins: 18
                                y: 16
                                spacing: 24
                                ColumnLayout {
                                    id: pairControls
                                    Layout.fillWidth: true
                                    spacing: 6
                                    Heading { text: qsTr("Pair a phone") }
                                    Body {
                                        Layout.fillWidth: true
                                        text: qsTr("Choose what this device can access, then scan in ZDesk on Android.")
                                    }
                                    Option { id: control; text: qsTr("Keyboard and pointer"); checked: true }
                                    Option { id: metrics; text: qsTr("System metrics"); checked: true }
                                    Option { id: files; text: qsTr("Read files"); checked: false }
                                    Option { id: terminal; text: qsTr("Remote terminal"); checked: false }
                                    Body {
                                        visible: terminal.checked
                                        Layout.fillWidth: true
                                        text: qsTr("Terminal commands run as your Linux user.")
                                    }
                                    RowLayout {
                                        spacing: 8
                                        Layout.topMargin: 5
                                        Action {
                                            text: host.qr.length > 0 ? qsTr("New QR") : qsTr("Show pairing QR")
                                            kind: "primary"
                                            iconName: "qr"
                                            enabled: window.online
                                            onClicked: host.pair(control.checked, metrics.checked, files.checked, terminal.checked)
                                        }
                                        Action {
                                            visible: host.qr.length > 0
                                            text: qsTr("Cancel QR")
                                            onClicked: host.cancelPairing()
                                        }
                                    }
                                }

                                Rectangle {
                                    id: qrTile
                                    Layout.alignment: Qt.AlignVCenter
                                    Layout.preferredWidth: window.width < 890 ? 164 : 223
                                    implicitHeight: width
                                    radius: 13
                                    color: "#141b25"
                                    border.color: window.edge
                                    ColumnLayout {
                                        anchors.centerIn: parent
                                        width: parent.width - 20
                                        spacing: 8
                                        Glyph {
                                            name: "qr"
                                            Layout.alignment: Qt.AlignHCenter
                                            Layout.preferredWidth: 34
                                            Layout.preferredHeight: 34
                                        }
                                        Body {
                                            text: qsTr("One scan per invite")
                                            horizontalAlignment: Text.AlignHCenter
                                            Layout.fillWidth: true
                                        }
                                    }
                                }
                            }
                        }
                    }

                    ColumnLayout {
                        visible: window.page === 1
                        Layout.fillWidth: true
                        spacing: 17

                        Panel {
                            implicitHeight: outgoing.implicitHeight + 42
                            ColumnLayout {
                                id: outgoing
                                anchors.left: parent.left
                                anchors.right: parent.right
                                anchors.margins: 20
                                y: 20
                                spacing: 10
                                Heading { text: qsTr("Connect to a desktop") }
                                Body {
                                    text: qsTr("Open the native desktop client to view or control another ZDesk host.")
                                    Layout.fillWidth: true
                                }
                                Action {
                                    text: qsTr("Open desktop client")
                                    kind: "primary"
                                    iconName: "outgoing"
                                    onClicked: host.openClient()
                                }
                            }
                        }

                        Panel {
                            implicitHeight: trusted.implicitHeight + 42
                            ColumnLayout {
                                id: trusted
                                anchors.left: parent.left
                                anchors.right: parent.right
                                anchors.margins: 20
                                y: 20
                                spacing: 8
                                Heading { text: qsTr("Paired with this computer") }
                                Body {
                                    Layout.fillWidth: true
                                    text: window.online
                                        ? (host.paired === 1 ? qsTr("1 paired device") : qsTr("%1 paired devices").arg(host.paired))
                                        : qsTr("Start the host to check the paired device count.")
                                }
                                Action { text: qsTr("Go to host controls"); onClicked: window.page = 0 }
                            }
                        }
                    }

                    Panel {
                        visible: window.page === 2
                        implicitHeight: tailscale.implicitHeight + 42

                        ColumnLayout {
                            id: tailscale
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.margins: 20
                            y: 20
                            spacing: 12

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 12
                                Rectangle {
                                    Layout.preferredWidth: 47
                                    Layout.preferredHeight: 47
                                    radius: 10
                                    color: "#213d38"
                                    Glyph { anchors.centerIn: parent; name: "network"; tint: window.accent }
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 3
                                    Heading { text: host.auth }
                                    Body {
                                        Layout.fillWidth: true
                                        text: qsTr("Sign in to the same tailnet you use on your phone.")
                                    }
                                }
                            }
                            Rectangle { height: 1; Layout.fillWidth: true; color: window.edge }
                            RowLayout {
                                Action {
                                    visible: !host.loginBusy
                                    enabled: window.offline
                                    text: qsTr("Check or sign in")
                                    kind: "primary"
                                    onClicked: host.signIn()
                                }
                                Action {
                                    visible: host.browserReady
                                    text: qsTr("Open browser")
                                    kind: "primary"
                                    onClicked: host.openBrowser()
                                }
                                Action {
                                    visible: host.loginBusy
                                    text: qsTr("Cancel sign-in")
                                    onClicked: host.cancelSignIn()
                                }
                            }
                            Body {
                                Layout.fillWidth: true
                                visible: !window.offline
                                text: qsTr("Stop the host to check or renew sign-in.")
                            }
                        }
                    }
                }
            }
        }
    }

    Dialog {
        id: pairingDialog
        title: qsTr("Scan with ZDesk")
        modal: true
        width: Math.min(window.width - 56, 492)
        padding: 18
        anchors.centerIn: Overlay.overlay
        closePolicy: Popup.CloseOnEscape
        onClosed: {
            if (host.qr.length > 0 && host.state === "online")
                host.cancelPairing()
        }
        contentItem: ColumnLayout {
            spacing: 10
            Layout.fillWidth: true
            Body {
                text: qsTr("Open ZDesk on Android and choose Scan QR.")
                Layout.fillWidth: true
            }
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(window.height - 170, width)
                color: "#ffffff"
                radius: 10
                Image {
                    property int modules: Math.max(1, Math.round(sourceSize.width / 6))
                    anchors.centerIn: parent
                    width: Math.max(modules, Math.floor((Math.min(parent.width, parent.height) - 18) / modules) * modules)
                    height: width
                    source: host.qr
                    fillMode: Image.PreserveAspectFit
                    smooth: false
                    cache: false
                    Accessible.name: qsTr("Scan this ZDesk pairing QR")
                    Accessible.role: Accessible.Graphic
                }
            }
            RowLayout {
                Layout.fillWidth: true
                Body {
                    Layout.fillWidth: true
                    text: qsTr("Expires in %1:%2").arg(Math.floor(host.remaining / 60))
                        .arg(("0" + (host.remaining % 60)).slice(-2))
                }
                Action { text: qsTr("Cancel invitation"); onClicked: pairingDialog.close() }
            }
        }
    }

    Dialog {
        id: stopDialog
        title: qsTr("Stop this host?")
        modal: true
        anchors.centerIn: Overlay.overlay
        width: 350
        standardButtons: Dialog.Ok | Dialog.Cancel
        onAccepted: host.stop()
        Body { text: qsTr("Connected devices will be disconnected."); width: 300 }
    }
}
