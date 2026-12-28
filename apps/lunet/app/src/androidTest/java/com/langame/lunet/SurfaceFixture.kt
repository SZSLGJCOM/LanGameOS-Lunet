package com.langame.lunet

import android.content.ContentValues
import android.content.Context
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.MediaMuxer
import android.net.Uri
import android.provider.MediaStore

/** Generates owned, synthetic SDR fixture pixels with the device's actual encoder. */
internal fun generateSurfaceFixture(context: Context, mime: String, target: VideoTarget? = null,
    encoderObserved: (String) -> Unit = {}): Uri {
    val width = target?.width ?: 1920; val height = target?.height ?: 1080
    val fps = target?.fps ?: 60.0; val frameCount = (fps * 1.5).toInt()
    val format = MediaFormat.createVideoFormat(mime, width, height).apply {
        setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible)
        setInteger(MediaFormat.KEY_BIT_RATE, 8_000_000)
        setFloat(MediaFormat.KEY_FRAME_RATE, fps.toFloat())
        setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
        setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
        setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
        setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
        setInteger(MediaFormat.KEY_PROFILE, if (mime == "video/hevc")
            MediaCodecInfo.CodecProfileLevel.HEVCProfileMain else MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
    }
    val values = ContentValues().apply {
        put(MediaStore.Video.Media.DISPLAY_NAME, "lunet-${mime.substringAfter('/')}-${width}x${height}-${fps}fps.mp4")
        put(MediaStore.Video.Media.MIME_TYPE, "video/mp4")
        put(MediaStore.Video.Media.RELATIVE_PATH, "Movies/Lunet")
        put(MediaStore.Video.Media.IS_PENDING, 1)
    }
    val uri = requireNotNull(context.contentResolver.insert(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, values))
    val codec = MediaCodec.createEncoderByType(mime)
    try {
        encoderObserved(codec.name)
        requireNotNull(context.contentResolver.openFileDescriptor(uri, "w")).use { fd ->
            val muxer = MediaMuxer(fd.fileDescriptor, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
            var started = false
            try {
                codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                codec.start()
                val info = MediaCodec.BufferInfo()
                var inputCount = 0; var track = -1; var eos = false; var ended = false
                val deadline = System.nanoTime() + 60_000_000_000L
                while (!ended) {
                    check(System.nanoTime() < deadline) { "Fixture encoder timed out" }
                    if (!eos) {
                        val input = codec.dequeueInputBuffer(10_000)
                        if (input >= 0) {
                            if (inputCount == frameCount) {
                                codec.queueInputBuffer(input, 0, 0, (inputCount * 1_000_000.0 / fps).toLong(), MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                                eos = true
                            } else {
                                val image = requireNotNull(codec.getInputImage(input))
                                image.planes.forEachIndexed { planeIndex, plane ->
                                    val planeWidth = if (planeIndex == 0) width else width / 2
                                    val planeHeight = if (planeIndex == 0) height else height / 2
                                    val row = ByteArray(plane.rowStride)
                                    for (column in 0 until planeWidth) {
                                        row[column * plane.pixelStride] = when (planeIndex) {
                                            0 -> (32 + ((column / 120 + inputCount / 5) % 6) * 32).toByte()
                                            1 -> 90.toByte()
                                            else -> 180.toByte()
                                        }
                                    }
                                    for (y in 0 until planeHeight) {
                                        val position = y * plane.rowStride
                                        plane.buffer.position(position)
                                        plane.buffer.put(row, 0, minOf(row.size, plane.buffer.remaining()))
                                    }
                                }
                                image.close()
                                codec.queueInputBuffer(input, 0, width * height * 3 / 2, (inputCount * 1_000_000.0 / fps).toLong(), 0)
                                inputCount++
                            }
                        }
                    }
                    val output = codec.dequeueOutputBuffer(info, 10_000)
                    if (output == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                        track = muxer.addTrack(codec.outputFormat); muxer.start(); started = true
                    } else if (output >= 0) {
                        if (info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) {
                            check(started)
                            muxer.writeSampleData(track, requireNotNull(codec.getOutputBuffer(output)), info)
                        }
                        ended = info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0
                        codec.releaseOutputBuffer(output, false)
                    }
                }
            } finally { if (started) muxer.stop(); muxer.release() }
        }
        context.contentResolver.update(uri, ContentValues().apply { put(MediaStore.Video.Media.IS_PENDING, 0) }, null, null)
        return uri
    } catch (error: Throwable) {
        context.contentResolver.delete(uri, null, null)
        throw error
    } finally { codec.release() }
}
