import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    color: "#161d1c"
    implicitWidth: 740
    implicitHeight: 490

    ColumnLayout {
        width: Math.min(parent.width - 64, 440)
        anchors.centerIn: parent
        spacing: 12

        Label {
            text: qsTr("ZDesk")
            color: "#e3ece9"
            font.pixelSize: 32
            font.weight: Font.DemiBold
        }

        Label {
            text: qsTr("Connect to an authorized Linux host.")
            color: "#adbFba"
            wrapMode: Text.WordWrap
            Layout.fillWidth: true
            Layout.bottomMargin: 8
        }

        Label { text: qsTr("Host or rendezvous address"); color: "#e3ece9" }
        TextField {
            id: host
            Layout.fillWidth: true
            placeholderText: "192.168.1.10:47950"
            maximumLength: 100
            color: "#e3ece9"
            placeholderTextColor: "#91a9a2"
            padding: 10
            background: Rectangle {
                color: "#263330"
                border.color: host.activeFocus ? "#88d9b7" : "#495b55"
                radius: 4
            }
        }

        Label { text: qsTr("Host certificate or connection profile"); color: "#e3ece9" }
        ScrollView {
            Layout.fillWidth: true
            Layout.preferredHeight: 88
            background: Rectangle {
                color: "#263330"
                border.color: certificate.activeFocus ? "#88d9b7" : "#495b55"
                radius: 4
            }
            TextArea {
                id: certificate
                wrapMode: TextArea.WrapAnywhere
                color: "#e3ece9"
                placeholderText: qsTr("Paste the details provided by the host owner")
                placeholderTextColor: "#91a9a2"
                selectByMouse: true
                padding: 10
                onTextChanged: if (length > 8192) remove(8192, length)
            }
        }

        RowLayout {
            Button {
                id: connectButton
                text: qsTr("Connect")
                enabled: host.text.trim().length > 0 && certificate.text.trim().length > 0
                highlighted: true
                palette.highlight: "#88d9b7"
                palette.highlightedText: "#102c22"
                onClicked: zdesk.connectTo(host.text, certificate.text)
            }
            Button {
                text: qsTr("Workspace")
                enabled: connectButton.enabled
                onClicked: zdesk.connectWorkspace(host.text, certificate.text)
            }
            Button {
                text: qsTr("Copy my certificate")
                onClicked: zdesk.copyCertificate()
            }
        }

        Label {
            text: zdesk.message
            color: "#adbFba"
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            visible: text.length > 0
        }
        Button {
            text: qsTr("Connection Doctor")
            visible: zdesk.hasReport
            onClicked: zdesk.showConnectionDoctor()
        }
    }
}
