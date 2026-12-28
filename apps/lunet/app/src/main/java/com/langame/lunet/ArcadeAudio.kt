package com.langame.lunet

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.widget.Toast

/** Each interval of active play owns one track. Pausing discards buffered audio. */
internal class ArcadeAudio(private val context: Context, private val pause: () -> Unit) {
    private val manager = context.getSystemService(AudioManager::class.java)
    private val ui = Handler(Looper.getMainLooper())
    private val attributes = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_GAME)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build()
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(attributes)
        .setOnAudioFocusChangeListener({ change ->
            if (worker != null && change < 0) pause()
        }, ui).build()
    private var worker: Thread? = null

    fun start(handle: Long) {
        if (manager?.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            muted()
            return
        }
        val thread = Thread({
            try {
                pump(handle)
            } catch (_: InterruptedException) {
                // Pause, surface loss or game exit.
            } catch (error: IllegalStateException) {
                unavailable(error)
            } catch (error: UnsupportedOperationException) {
                unavailable(error)
            }
        }, "lunet-arcade-audio")
        worker = thread
        thread.start()
    }

    private fun unavailable(error: Exception) {
        val owner = Thread.currentThread()
        ui.post {
            if (worker === owner) {
                Log.w("ArcadeAudio", "Playback interrupted", error)
                stop()
                muted()
            }
        }
    }

    private fun muted() = Toast.makeText(context, R.string.arcade_player_no_audio, Toast.LENGTH_LONG).show()

    fun stop() {
        val thread = worker ?: return
        worker = null
        thread.interrupt()
        manager?.abandonAudioFocusRequest(focus)
    }

    private fun pump(handle: Long) {
        val stereo = AudioFormat.CHANNEL_OUT_STEREO
        val format = AudioFormat.ENCODING_PCM_16BIT
        val minimum = AudioTrack.getMinBufferSize(48_000, stereo, format)
        check(minimum > 0) { "48 kHz PCM16 stereo unavailable" }
        val track = AudioTrack.Builder().setAudioAttributes(attributes)
            .setAudioFormat(AudioFormat.Builder().setSampleRate(48_000).setChannelMask(stereo)
                .setEncoding(format).build())
            .setBufferSizeInBytes(maxOf(minimum, 960 * 4))
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY).build()
        try {
            track.play()
            while (!Thread.currentThread().isInterrupted) {
                val samples = ArcadeNative.pollAudio(handle)
                if (samples == null || samples.isEmpty()) {
                    Thread.sleep(3)
                    continue
                }
                var offset = 0
                while (offset < samples.size && !Thread.currentThread().isInterrupted) {
                    val written = track.write(samples, offset, samples.size - offset, AudioTrack.WRITE_NON_BLOCKING)
                    check(written >= 0) { "AudioTrack write failed ($written)" }
                    if (written == 0) Thread.sleep(2) else offset += written
                }
            }
        } finally {
            track.release()
        }
    }
}
