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
    color: "#11131a"

    property int page: 0
    readonly property color navigation: "#15171f"
    readonly property color surface: "#181b24"
    readonly property color raised: "#222837"
    readonly property color edge: "#303746"
    readonly property color outline: "#848da3"
    readonly property color ink: "#f4f5fa"
    readonly property color secondary: "#b3bacc"
    readonly property color accent: "#b8c7ff"
    readonly property color accentInk: "#14214b"
    readonly property color selected: "#283659"
    readonly property color selectedInk: "#dce4ff"
    readonly property color attention: "#ffa8a6"
    readonly property bool online: host.state === "online"
    readonly property bool offline: host.state === "offline"
    readonly property string transportLabel: host.transport === "tailnet" ? qsTr("Tailscale") : qsTr("Local network")
    readonly property string hostLabel: online ? (host.inUse ? qsTr("Session active") : qsTr("Ready for connections"))
        : offline ? qsTr("Host stopped") : host.state === "starting" ? qsTr("Starting host…") : qsTr("Stopping host…")

    function permissions(device) {
        const workspace = device.workspace
        const labels = [device.control ? qsTr("View and control") : qsTr("View screen")]
        if (workspace.metrics) labels.push(qsTr("Metrics"))
        if (workspace.files) labels.push(workspace.files_read_only ? qsTr("Read files") : qsTr("Manage files"))
        if (workspace.terminal) labels.push(qsTr("Terminal"))
        if (workspace.clipboard) labels.push(qsTr("Clipboard"))
        return labels.join("  ·  ")
    }

    palette.window: window.color
    palette.windowText: ink
    palette.text: ink
    palette.base: surface
    palette.button: surface
    palette.buttonText: ink
    palette.highlight: accent
    palette.highlightedText: accentInk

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
        font.pixelSize: 16
        font.weight: Font.DemiBold
        wrapMode: Text.WordWrap
    }

    component Body: Label {
        color: window.secondary
        font.pixelSize: 14
        wrapMode: Text.WordWrap
        lineHeight: 1.22
    }

    component Section: Label {
        color: window.secondary
        font.pixelSize: 13
        font.weight: Font.DemiBold
    }

    component Rule: Rectangle {
        Layout.fillWidth: true
        height: 1
        color: window.edge
    }

    component Group: Rectangle {
        color: window.surface
        radius: 6
        border.color: window.edge
        Layout.fillWidth: true
    }

    component Sheet: Dialog {
        modal: true
        padding: 17
        anchors.centerIn: Overlay.overlay
        background: Rectangle {
            color: window.surface
            border.color: window.edge
            radius: 12
        }
    }

    component Action: Button {
        id: action
        property bool primary: false
        property bool destructive: false
        implicitHeight: 38
        implicitWidth: caption.implicitWidth + 26
        hoverEnabled: true
        font.pixelSize: 14
        font.weight: Font.DemiBold
        padding: 8
        contentItem: Label {
            id: caption
            text: action.text
            font: action.font
            color: action.destructive ? (action.primary ? "#450d10" : window.attention)
                : action.primary ? window.accentInk : window.accent
            horizontalAlignment: Text.AlignHCenter
            verticalAlignment: Text.AlignVCenter
            elide: Text.ElideRight
            opacity: action.enabled ? 1 : 0.44
        }
        background: Rectangle {
            radius: 8
            color: action.primary
                ? (action.destructive ? window.attention
                    : action.down ? "#94a5eb" : action.hovered ? "#bac7ff" : window.accent)
                : (action.down ? "#343f58" : action.hovered ? window.raised : "transparent")
            border.color: action.activeFocus ? (action.primary ? window.accentInk : window.accent) : "transparent"
            opacity: action.enabled ? 1 : 0.4
        }
    }

    component Nav: Button {
        id: nav
        required property string symbol
        required property int index
        Layout.fillWidth: true
        implicitHeight: 43
        hoverEnabled: true
        checkable: true
        autoExclusive: true
        checked: window.page === index
        onClicked: window.page = index
        leftPadding: 12
        contentItem: RowLayout {
            spacing: 10
            Glyph { name: nav.symbol; tint: nav.checked ? window.selectedInk : window.secondary }
            Label {
                text: nav.text
                color: nav.checked ? window.selectedInk : window.secondary
                font.pixelSize: 14
                font.weight: nav.checked ? Font.DemiBold : Font.Medium
                Layout.fillWidth: true
            }
        }
        background: Rectangle {
            radius: 8
            color: nav.checked ? window.selected : nav.hovered ? window.raised : "transparent"
            border.color: nav.activeFocus ? window.accent : "transparent"
        }
    }

    component Option: CheckBox {
        id: option
        font.pixelSize: 14
        implicitHeight: 32
        leftPadding: 0
        spacing: 8
        indicator: Rectangle {
            x: option.leftPadding
            y: Math.round((option.height - height) / 2)
            width: 18
            height: 18
            radius: 4
            color: option.checked ? window.accent : "transparent"
            border.color: option.checked || option.activeFocus ? window.accent : window.outline
            Text {
                anchors.centerIn: parent
                text: "✓"
                font.pixelSize: 13
                font.weight: Font.Bold
                color: window.accentInk
                visible: option.checked
            }
        }
        contentItem: Label {
            text: option.text
            font: option.font
            color: window.ink
            verticalAlignment: Text.AlignVCenter
            leftPadding: option.indicator.width + option.spacing
        }
    }

    component Choice: ComboBox {
        id: choice
        implicitHeight: 38
        font.pixelSize: 14
        palette.buttonText: window.ink
        palette.window: window.surface
        palette.text: window.ink
        palette.highlight: window.selected
        palette.button: window.raised
        background: Rectangle {
            radius: 8
            color: window.raised
            border.color: choice.activeFocus ? window.accent : window.edge
            opacity: choice.enabled ? 1 : 0.65
        }
        indicator: Label {
            x: parent.width - width - 11
            anchors.verticalCenter: parent.verticalCenter
            text: "⌄"
            font.pixelSize: 17
            color: window.secondary
        }
    }

    component Field: TextField {
        id: field
        implicitHeight: 42
        font.pixelSize: 14
        color: window.ink
        placeholderTextColor: window.secondary
        selectByMouse: true
        leftPadding: 12
        rightPadding: 12
        background: Rectangle {
            radius: 8
            color: window.raised
            border.color: field.activeFocus ? window.accent : window.edge
        }
    }

    RowLayout {
        anchors.fill: parent
        spacing: 0

        Rectangle {
            color: window.navigation
            Layout.preferredWidth: window.width < 860 ? 174 : 206
            Layout.fillHeight: true
            Rectangle { width: 1; height: parent.height; anchors.right: parent.right; color: window.edge }

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: 14
                spacing: 6
                RowLayout {
                    Layout.topMargin: 11
                    Layout.bottomMargin: 26
                    spacing: 10
                    Image {
                        Layout.preferredWidth: 32
                        Layout.preferredHeight: 32
                        source: "qrc:/brand/com.zerobits.zdesk.svg"
                        sourceSize.width: 64
                        sourceSize.height: 64
                        smooth: true
                    }
                    Heading { text: "ZDesk"; font.pixelSize: 23 }
                }
                Nav { index: 0; text: qsTr("This computer"); symbol: "host" }
                Nav { index: 1; text: qsTr("Devices"); symbol: "devices" }
                Nav { index: 2; text: qsTr("Tailscale"); symbol: "network" }
                Item { Layout.fillHeight: true }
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
                implicitHeight: content.implicitHeight + 52

                ColumnLayout {
                    id: content
                    width: Math.min(parent.width - (window.width < 920 ? 36 : 88), 860)
                    anchors.horizontalCenter: parent.horizontalCenter
                    y: 30
                    spacing: 20

                    RowLayout {
                        Layout.fillWidth: true
                        Layout.bottomMargin: 3
                        Heading {
                            Layout.fillWidth: true
                            text: window.page === 0 ? qsTr("This computer") : window.page === 1 ? qsTr("Devices") : qsTr("Tailscale")
                            font.pixelSize: 27
                        }
                        Action {
                            visible: window.page === 0
                            text: qsTr("Refresh")
                            onClicked: host.refresh()
                        }
                        Action {
                            visible: window.page === 2
                            text: qsTr("Add account")
                            primary: true
                            enabled: !host.loginBusy && !host.removeBusy && (window.online || window.offline)
                            onClicked: {
                                accountDialog.method = 0
                                accountName.clear()
                                authKey.clear()
                                accountDialog.open()
                            }
                        }
                    }

                    Body {
                        visible: host.message.length > 0 && host.messagePage === window.page
                        Layout.fillWidth: true
                        text: host.message
                        color: host.failed ? window.attention : window.secondary
                        Accessible.role: Accessible.AlertMessage
                    }

                    ColumnLayout {
                        visible: window.page === 0
                        Layout.fillWidth: true
                        spacing: 17
                        Group {
                            color: window.surface
                            implicitHeight: hostSummary.implicitHeight + 36
                            ColumnLayout {
                                id: hostSummary
                                x: 18; y: 18
                                width: parent.width - 36
                                spacing: 12
                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: 12
                                    Glyph { name: "host"; tint: window.accent }
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 3
                                        Heading { Layout.fillWidth: true; text: window.hostLabel }
                                        Body { Layout.fillWidth: true; text: window.transportLabel }
                                    }
                                    Action {
                                        text: window.online ? qsTr("Stop host") : qsTr("Start host")
                                        primary: !window.online
                                        enabled: (window.online || window.offline) && !host.loginBusy && !host.removeBusy
                                        onClicked: window.online ? stopDialog.open() : host.start()
                                    }
                                }
                                Rule { visible: window.online }
                                GridLayout {
                                    visible: window.online
                                    Layout.fillWidth: true
                                    columns: width > 600 ? 3 : 1
                                    columnSpacing: 15
                                    rowSpacing: 5
                                    TextEdit {
                                        visible: host.address.length > 0
                                        Layout.fillWidth: true
                                        text: host.address
                                        color: window.secondary
                                        font.family: "monospace"
                                        font.pixelSize: 13
                                        readOnly: true
                                        selectByMouse: true
                                        Accessible.name: qsTr("Host address")
                                    }
                                    Body {
                                        visible: window.online && host.input.length > 0
                                        Layout.fillWidth: true
                                        text: host.input === "hyprland" ? qsTr("Hyprland input ready")
                                            : host.input === "portal" || host.input === "x11" ? qsTr("Keyboard and pointer ready")
                                            : qsTr("Keyboard and pointer unavailable")
                                        color: host.input === "unavailable" ? window.attention : window.secondary
                                    }
                                    Body {
                                        visible: window.online && host.monitor.length > 0
                                        Layout.fillWidth: true
                                        text: host.monitor === "saved" ? qsTr("Monitor permission saved")
                                            : host.monitor === "x11" ? qsTr("Monitor capture ready")
                                            : qsTr("Monitor selection requires local approval")
                                        color: host.monitor === "approval_required" ? window.attention : window.secondary
                                    }
                                }
                                Action {
                                    visible: window.online && host.monitor === "approval_required"
                                    text: host.monitorApprovalBusy ? qsTr("Waiting for monitor selection…") : qsTr("Approve monitor")
                                    enabled: !host.inUse && !host.monitorApprovalBusy
                                    onClicked: host.approveMonitor()
                                }
                            }
                        }

                        Group {
                            visible: host.handoffDevice.length > 0
                            implicitHeight: handoffControls.implicitHeight + 34
                            RowLayout {
                                id: handoffControls
                                x: 17; y: 17
                                width: parent.width - 34
                                Heading {
                                    Layout.fillWidth: true
                                    text: qsTr("Device %1 is waiting").arg(host.handoffDevice.slice(0, 8))
                                }
                                Action {
                                    text: qsTr("Hand off")
                                    primary: true
                                    onClicked: host.handoff(host.handoffDevice)
                                }
                            }
                        }

                        GridLayout {
                            Layout.fillWidth: true
                            columns: width >= 720 ? 2 : 1
                            columnSpacing: 20
                            rowSpacing: 20

                            Group {
                                Layout.preferredWidth: 1
                                Layout.fillHeight: true
                                implicitHeight: hostSettings.implicitHeight + 34
                                ColumnLayout {
                                    id: hostSettings
                                    x: 17; y: 17
                                    width: parent.width - 34
                                    spacing: 8
                                    Heading { text: qsTr("Host settings"); Layout.bottomMargin: 7 }
                                    Section { text: qsTr("Connection") }
                                    Choice {
                                        Layout.fillWidth: true
                                        enabled: window.offline
                                        model: [qsTr("Local network"), qsTr("Tailscale")]
                                        currentIndex: host.transport === "tailnet" ? 1 : 0
                                        onActivated: index => host.setTransport(index === 1 ? "tailnet" : "lan")
                                        Accessible.name: qsTr("Host connection")
                                    }
                                    Section { text: qsTr("Files access"); Layout.topMargin: 4 }
                                    Choice {
                                        Layout.fillWidth: true
                                        enabled: window.offline
                                        model: [qsTr("ZDesk-Share · read only"), qsTr("Linux filesystem · read only")]
                                        currentIndex: host.scope === "system" ? 1 : 0
                                        onActivated: index => host.setScope(index === 1 ? "system" : "share")
                                        Accessible.name: qsTr("File access scope")
                                    }
                                    Body {
                                        visible: window.online && host.fileRoot.length > 0
                                        Layout.fillWidth: true
                                        text: qsTr("Shared path  %1").arg(host.fileRoot)
                                        wrapMode: Text.Wrap
                                    }
                                    Option {
                                        text: qsTr("Start at graphical login")
                                        checked: host.startAtLogin
                                        onToggled: host.setStartAtLogin(checked)
                                    }
                                }
                            }

                            Group {
                                Layout.preferredWidth: 1
                                Layout.fillHeight: true
                                implicitHeight: pairSettings.implicitHeight + 34
                                ColumnLayout {
                                    id: pairSettings
                                    x: 17; y: 17
                                    width: parent.width - 34
                                    spacing: 8
                                    RowLayout {
                                        Layout.fillWidth: true
                                        Heading { text: qsTr("Pair a phone"); Layout.fillWidth: true }
                                        Glyph { name: "qr"; tint: window.accent }
                                    }
                                    Section { text: qsTr("Device permissions"); Layout.topMargin: 4 }
                                    GridLayout {
                                        Layout.fillWidth: true
                                        columns: width >= 355 ? 2 : 1
                                        rowSpacing: 1
                                        columnSpacing: 15
                                        Option {
                                            id: control
                                            text: qsTr("Keyboard and pointer")
                                            enabled: host.input !== "unavailable"
                                            checked: enabled
                                        }
                                        Option { id: metrics; text: qsTr("System metrics"); checked: true }
                                        Option { id: files; text: qsTr("Read files") }
                                        Option { id: terminal; text: qsTr("Remote terminal") }
                                    }
                                    Body {
                                        Layout.fillWidth: true
                                        visible: terminal.checked || !window.online
                                        text: !window.online ? qsTr("Start the host to generate a pairing code.")
                                            : qsTr("Terminal commands run as your Linux user.")
                                    }
                                    Action {
                                        Layout.topMargin: 6
                                        Layout.alignment: Qt.AlignRight
                                        text: qsTr("Show pairing QR")
                                        primary: true
                                        enabled: window.online
                                        onClicked: host.pair(control.enabled && control.checked, metrics.checked, files.checked, terminal.checked)
                                    }
                                }
                            }
                        }
                    }

                    ColumnLayout {
                        visible: window.page === 1
                        Layout.fillWidth: true
                        spacing: 14

                        Group {
                            implicitHeight: outgoing.implicitHeight + 34
                            RowLayout {
                                id: outgoing
                                x: 17; y: 17
                                width: parent.width - 34
                                spacing: 12
                                Glyph { name: "outgoing"; tint: window.accent }
                                Heading { text: qsTr("Connect to a desktop"); Layout.fillWidth: true }
                                Action { text: qsTr("Open client"); primary: true; onClicked: host.openClient() }
                            }
                        }
                        Group {
                            implicitHeight: pairedDevices.implicitHeight + 34
                            ColumnLayout {
                                id: pairedDevices
                                x: 17; y: 17
                                width: parent.width - 34
                                spacing: 9
                                RowLayout {
                                    Layout.fillWidth: true
                                    Heading { text: qsTr("Trusted devices"); Layout.fillWidth: true }
                                    Action { text: qsTr("Pair a phone"); onClicked: window.page = 0 }
                                }
                                Body {
                                    visible: !window.online || host.paired === 0
                                    Layout.fillWidth: true
                                    text: !window.online ? qsTr("Start the host to manage pairing permissions.")
                                        : qsTr("No phones paired yet.")
                                }
                                Repeater {
                                    model: host.devices
                                    delegate: ColumnLayout {
                                        required property var modelData
                                        Layout.fillWidth: true
                                        spacing: 9
                                        Rule {}
                                        RowLayout {
                                            Layout.fillWidth: true
                                            spacing: 11
                                            Glyph { name: "devices"; tint: window.accent }
                                            ColumnLayout {
                                                Layout.fillWidth: true
                                                spacing: 2
                                                Heading { text: qsTr("Device %1").arg(modelData.id.slice(0, 8)) }
                                                Body { Layout.fillWidth: true; text: window.permissions(modelData) }
                                            }
                                            Body {
                                                visible: modelData.id === host.activeDevice
                                                text: qsTr("In session")
                                                color: window.accent
                                            }
                                            Action {
                                                text: qsTr("Remove")
                                                destructive: true
                                                onClicked: {
                                                    revokeDialog.deviceId = modelData.id
                                                    revokeDialog.open()
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    ColumnLayout {
                        visible: window.page === 2
                        Layout.fillWidth: true
                        spacing: 12

                        Group {
                            implicitHeight: tailnetStatus.implicitHeight + 34
                            RowLayout {
                                id: tailnetStatus
                                x: 17; y: 17
                                width: parent.width - 34
                                spacing: 12
                                Glyph {
                                    name: "network"
                                    tint: window.online && host.transport === "tailnet" ? window.accent : window.secondary
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 4
                                    Heading { text: host.auth; Layout.fillWidth: true }
                                    Body {
                                        Layout.fillWidth: true
                                        visible: host.accounts.length === 0
                                        text: qsTr("Use Tailscale to reach this computer outside your local network.")
                                    }
                                }
                                Action {
                                    visible: window.offline && host.account.length > 0 && host.accounts.length > 0
                                        && !host.loginBusy && !host.removeBusy
                                    text: qsTr("Check sign-in")
                                    onClicked: host.signIn()
                                }
                            }
                        }

                        Group {
                            visible: host.accounts.length > 0
                            implicitHeight: accountList.implicitHeight
                            ColumnLayout {
                                id: accountList
                                width: parent.width
                                spacing: 0
                                Repeater {
                                    model: host.accounts
                                    delegate: ColumnLayout {
                                        required property var modelData
                                        required property int index
                                        Layout.fillWidth: true
                                        spacing: 0
                                        Rule { visible: index > 0; Layout.leftMargin: 16; Layout.rightMargin: 16 }
                                        RowLayout {
                                            Layout.fillWidth: true
                                            Layout.leftMargin: 16
                                            Layout.rightMargin: 12
                                            Layout.minimumHeight: 57
                                            spacing: 10
                                            Glyph { name: "network"; tint: modelData.id === host.account ? window.accent : window.secondary }
                                            Heading {
                                                Layout.fillWidth: true
                                                text: modelData.name
                                            }
                                            Body {
                                                visible: modelData.id === host.account || modelData.id === host.runningAccount
                                                text: modelData.id === host.runningAccount ? qsTr("In use") : qsTr("Selected")
                                            }
                                            Action {
                                                visible: modelData.id !== host.account
                                                enabled: !host.loginBusy && !host.removeBusy && (window.online || window.offline)
                                                text: qsTr("Use account")
                                                onClicked: {
                                                    if (host.runningAccount.length > 0) {
                                                        switchDialog.targetId = modelData.id
                                                        switchDialog.targetName = modelData.name
                                                        switchDialog.open()
                                                    } else {
                                                        host.useAccount(modelData.id)
                                                    }
                                                }
                                            }
                                            Action {
                                                text: qsTr("Remove")
                                                destructive: true
                                                enabled: !host.loginBusy && !host.removeBusy && (window.online || window.offline)
                                                onClicked: {
                                                    removeDialog.targetId = modelData.id
                                                    removeDialog.targetName = modelData.name
                                                    removeDialog.open()
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        RowLayout {
                            visible: host.loginBusy
                            Layout.fillWidth: true
                            Body {
                                Layout.fillWidth: true
                                text: host.browserReady ? qsTr("Waiting for browser approval…") : qsTr("Checking authorization…")
                            }
                            Action {
                                visible: host.browserReady
                                text: qsTr("Open browser")
                                onClicked: host.openBrowser()
                            }
                            Action { text: qsTr("Cancel"); onClicked: host.cancelSignIn() }
                        }
                    }
                }
            }
        }
    }

    Sheet {
        id: revokeDialog
        property string deviceId
        title: qsTr("Remove device %1?").arg(deviceId.slice(0, 8))
        width: 390
        contentItem: ColumnLayout {
            spacing: 13
            Body {
                Layout.fillWidth: true
                text: host.activeDevice === revokeDialog.deviceId
                    ? qsTr("This ends the active session. The device will need a new pairing QR.")
                    : qsTr("This device will need a new pairing QR to connect.")
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Action { text: qsTr("Cancel"); onClicked: revokeDialog.close() }
                Action {
                    text: qsTr("Remove pairing")
                    primary: true
                    destructive: true
                    enabled: window.online
                    onClicked: {
                        host.revoke(revokeDialog.deviceId)
                        revokeDialog.close()
                    }
                }
            }
        }
    }

    Sheet {
        id: accountDialog
        property int method: 0
        title: qsTr("Add Tailscale account")
        width: Math.min(window.width - 56, 437)
        onClosed: authKey.clear()
        contentItem: ColumnLayout {
            spacing: 13
            RowLayout {
                Layout.fillWidth: true
                Action {
                    text: qsTr("Browser")
                    primary: accountDialog.method === 0
                    onClicked: {
                        accountDialog.method = 0
                        authKey.clear()
                    }
                }
                Action {
                    text: qsTr("Auth key")
                    primary: accountDialog.method === 1
                    onClicked: {
                        accountDialog.method = 1
                        authKey.forceActiveFocus()
                    }
                }
                Item { Layout.fillWidth: true }
            }
            Field {
                id: accountName
                Layout.fillWidth: true
                placeholderText: qsTr("Account name (optional)")
                maximumLength: 48
                Accessible.name: qsTr("Account name")
            }
            Field {
                id: authKey
                Layout.fillWidth: true
                visible: accountDialog.method === 1
                placeholderText: qsTr("tskey-auth-…")
                echoMode: TextInput.Password
                maximumLength: 4096
                inputMethodHints: Qt.ImhHiddenText | Qt.ImhNoPredictiveText
                Accessible.name: qsTr("Tailscale auth key")
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Action { text: qsTr("Cancel"); onClicked: accountDialog.close() }
                Action {
                    primary: true
                    text: accountDialog.method === 0 ? qsTr("Continue in browser") : qsTr("Use auth key")
                    enabled: accountDialog.method === 0
                        || (authKey.text.trim().startsWith("tskey-auth-") && authKey.text.trim().length > 11)
                    onClicked: {
                        host.addAccount(accountName.text, authKey.text, accountDialog.method === 1)
                        authKey.clear()
                        accountDialog.close()
                    }
                }
            }
        }
    }

    Sheet {
        id: switchDialog
        property string targetId
        property string targetName
        title: qsTr("Switch Tailscale account?")
        width: 368
        contentItem: ColumnLayout {
            spacing: 14
            Body {
                Layout.fillWidth: true
                text: qsTr("The host restarts with %1. Active sessions will disconnect.").arg(switchDialog.targetName)
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Action { text: qsTr("Cancel"); onClicked: switchDialog.close() }
                Action {
                    text: qsTr("Switch account")
                    primary: true
                    onClicked: {
                        host.useAccount(switchDialog.targetId)
                        switchDialog.close()
                    }
                }
            }
        }
    }

    Sheet {
        id: removeDialog
        property string targetId
        property string targetName
        title: qsTr("Remove Tailscale account?")
        width: 392
        contentItem: ColumnLayout {
            spacing: 12
            Body {
                Layout.fillWidth: true
                text: qsTr("Remove %1 and its local sign-in data from ZDesk?").arg(removeDialog.targetName)
            }
            Body {
                visible: host.runningAccount === removeDialog.targetId
                Layout.fillWidth: true
                color: window.attention
                text: qsTr("The host will stop and active sessions will disconnect.")
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Action { text: qsTr("Cancel"); onClicked: removeDialog.close() }
                Action {
                    text: qsTr("Remove account")
                    primary: true
                    destructive: true
                    onClicked: {
                        host.removeAccount(removeDialog.targetId)
                        removeDialog.close()
                    }
                }
            }
        }
    }

    Sheet {
        id: pairingDialog
        title: qsTr("Scan with ZDesk")
        width: Math.min(window.width - 56, 492)
        closePolicy: Popup.CloseOnEscape
        onClosed: {
            if (host.qr.length > 0 && host.state === "online")
                host.cancelPairing()
        }
        contentItem: ColumnLayout {
            spacing: 10
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(window.height - 164, width)
                color: "#ffffff"
                radius: 8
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

    Sheet {
        id: stopDialog
        title: qsTr("Stop this host?")
        width: 350
        standardButtons: Dialog.Ok | Dialog.Cancel
        onAccepted: host.stop()
        Body { text: qsTr("Connected devices will be disconnected."); width: 300 }
    }
}
