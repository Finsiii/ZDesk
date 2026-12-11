package com.zerobits.zdesk

import java.nio.ByteBuffer
import android.view.Surface

internal object NativeCore {
    init { System.loadLibrary("zdesk_client") }

    @JvmStatic external fun publicIdentity(path: String): String
    @JvmStatic external fun open(identity: String, address: String, pinned: String): Long
    @JvmStatic external fun openWorkspace(identityPath: String, address: String, hostCertificate: String): Long
    @JvmStatic external fun workspaceRequest(handle: Long, request: String): Boolean
    @JvmStatic external fun workspaceReply(handle: Long): String?
    @JvmStatic external fun details(handle: Long): String?
    @JvmStatic external fun input(handle: Long, kind: Int, a: Int, b: Int): Boolean
    @JvmStatic external fun frame(handle: Long, buffer: ByteBuffer, waitMs: Int): Long
    @JvmStatic external fun audio(handle: Long, buffer: ByteBuffer, waitMs: Int): Long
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
