package com.zerobits.zdesk

import android.content.ContentResolver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Bundle
import android.view.WindowManager
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.journeyapps.barcodescanner.CaptureActivity
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException

private const val MAX_IMAGE_BYTES = 8 * 1024 * 1024
private const val MAX_DECODE_EDGE = 1600

class PairingCaptureActivity : CaptureActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        super.onCreate(savedInstanceState)
    }
}

internal data class PairingHost(val device: HostDevice, val path: ConnectionPath)

internal fun readPairingLink(value: String): PairingHost? {
    val json = NativeCore.readPairingLink(value)?.let(::JSONObject) ?: return null
    val path = when (json.getInt("provider")) {
        ConnectionPath.Lan.id -> ConnectionPath.Lan
        ConnectionPath.Tailscale.id -> ConnectionPath.Tailscale
        else -> return null
    }
    return PairingHost(HostDevice("", json.getString("address"), json.getString("certificate")), path)
}

internal class PairingImageTooLarge : IOException()

internal fun readPairingImage(resolver: ContentResolver, source: Uri): String? {
    val encoded = resolver.openInputStream(source)?.use { input ->
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
        while (true) {
            val count = input.read(buffer)
            if (count == -1) break
            if (count == 0) throw IOException()
            if (count > MAX_IMAGE_BYTES - output.size()) throw PairingImageTooLarge()
            output.write(buffer, 0, count)
        }
        output.toByteArray()
    } ?: throw IOException()

    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(encoded, 0, encoded.size, options)
    if (options.outWidth <= 0 || options.outHeight <= 0) return null
    val longestEdge = maxOf(options.outWidth, options.outHeight)
    var sampleSize = 1
    while (longestEdge / sampleSize > MAX_DECODE_EDGE) sampleSize *= 2
    options.inJustDecodeBounds = false
    options.inSampleSize = sampleSize
    options.inPreferredConfig = Bitmap.Config.ARGB_8888
    val bitmap = BitmapFactory.decodeByteArray(encoded, 0, encoded.size, options) ?: return null
    val luminance = try {
        val pixels = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        RGBLuminanceSource(bitmap.width, bitmap.height, pixels)
    } finally {
        bitmap.recycle()
    }
    val reader = QRCodeReader()
    val hints = listOf(mapOf(DecodeHintType.TRY_HARDER to true), mapOf(DecodeHintType.PURE_BARCODE to true))
    for (sourceImage in listOf(luminance, luminance.invert())) {
        for (mode in hints) {
            try {
                return reader.decode(BinaryBitmap(HybridBinarizer(sourceImage)), mode).text
            } catch (_: ReaderException) {
                reader.reset()
            }
        }
    }
    return null
}
