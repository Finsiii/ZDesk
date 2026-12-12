package com.zerobits.zdesk

internal object MediaTiming {
    private const val CAPTURE_FLAG = 1L shl 61
    private const val CODEC_CAPTURE_FLAG = 1L shl 40

    fun timeUs(metadata: Long, shift: Int, fallback: Long): Long =
        if ((metadata and CAPTURE_FLAG) != 0L) {
            ((metadata xor CAPTURE_FLAG) ushr shift) or CODEC_CAPTURE_FLAG
        } else fallback

    fun withoutFlag(presentationUs: Long): Long = presentationUs and CODEC_CAPTURE_FLAG.inv()

    fun delayUs(handle: Long, presentationUs: Long): Int? =
        if ((presentationUs and CODEC_CAPTURE_FLAG) != 0L) {
            NativeCore.playoutDelay(handle, withoutFlag(presentationUs))
        } else null
}
