package com.zerobits.zdesk

import java.nio.ByteBuffer
import android.view.Surface

internal object NativeCore {
    init { System.loadLibrary("zdesk_client") }

    @JvmStatic external fun publicIdentity(path: String): String
    @JvmStatic external fun readLanLink(value: String): String?
    @JvmStatic external fun readPairingLink(value: String): String?
    @JvmStatic external fun redeemPairing(identity: String, link: String): String?
    @JvmStatic external fun tailscaleBuilt(): Boolean
    @JvmStatic external fun validateTailscaleEnrollment(value: String): Boolean
    @JvmStatic external fun startTailscaleLogin(configPath: String): Long
    @JvmStatic external fun pollTailscaleLogin(handle: Long): String
    @JvmStatic external fun cancelTailscaleLogin(handle: Long)
    @JvmStatic external fun updateTailscaleNetwork(interfaceName: String)
    @JvmStatic external fun setNetworkAvailable(available: Boolean)
    @JvmStatic external fun openSelected(identity: String, address: String, pinned: String, selection: Int, workspace: Boolean): Long
    @JvmStatic external fun workspaceRequest(handle: Long, generation: Int, request: String): Boolean
    @JvmStatic external fun workspaceReply(handle: Long): String?
    @JvmStatic external fun details(handle: Long): String?
    @JvmStatic external fun input(handle: Long, kind: Int, a: Int, b: Int): Boolean
    @JvmStatic external fun frame(handle: Long, buffer: ByteBuffer, waitMs: Int): Long
    @JvmStatic external fun audio(handle: Long, buffer: ByteBuffer, waitMs: Int): Long
    @JvmStatic external fun openDesktop(identity: String, address: String, pinned: String, provider: Int, height: Int): Long
    @JvmStatic external fun setStreamResolution(handle: Long, height: Int): Boolean
    @JvmStatic external fun playoutDelay(handle: Long, captureUs: Long): Int
    @JvmStatic external fun refreshStalledVideo(handle: Long, generation: Int, rendered: Long): Boolean
    @JvmStatic external fun close(handle: Long)
    @JvmStatic external fun openWindow(surface: Surface, width: Int, height: Int): Long
    @JvmStatic external fun closeWindow(handle: Long)
    @JvmStatic external fun openSoftwareDecoder(): Long
    @JvmStatic external fun closeSoftwareDecoder(handle: Long)
    @JvmStatic external fun softwareFrame(session: Long, decoder: Long, window: Long): Int
}

internal const val ABSOLUTE = 0
internal const val LEFT = 1
internal const val MIDDLE = 2
internal const val RIGHT = 3
internal const val SCROLL = 4
internal const val KEY = 5
internal const val RELEASE = 6
internal const val RELATIVE = 7
