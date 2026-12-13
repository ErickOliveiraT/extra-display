package dev.extradisplay

import android.app.Activity
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.MotionEvent
import android.graphics.Color
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.TextView
import java.io.DataInputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket

/**
 * Tela cheia com SurfaceView: conecta no servidor (127.0.0.1 via `adb reverse`, ou host:porta
 * passado no extra "host"), decodifica H.264 com MediaCodec e envia toques de volta.
 */
class DisplayActivity : Activity(), SurfaceHolder.Callback {
    private lateinit var view: SurfaceView
    private lateinit var status: TextView
    @Volatile private var out: OutputStream? = null
    @Volatile private var surface: Surface? = null
    @Volatile private var worker: Thread? = null
    private var host = "127.0.0.1"

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setShowWhenLocked(true); setTurnScreenOn(true)
        intent.getStringExtra("host")?.let { host = it }
        view = SurfaceView(this)
        view.holder.addCallback(this)
        status = TextView(this).apply {
            setTextColor(Color.WHITE); textSize = 20f; gravity = Gravity.CENTER
            setBackgroundColor(Color.BLACK); setPadding(64, 64, 64, 64)
        }
        setContentView(FrameLayout(this).apply {
            addView(view, FrameLayout.LayoutParams(-1, -1))
            addView(status, FrameLayout.LayoutParams(-1, -1))
        })
        showStatus("Extra Display\n\nConectando ao computador…")
        hideSystemUi()
    }

    /** Mensagem sobre a tela até o primeiro quadro chegar; `null` esconde. */
    private fun showStatus(msg: String?) = runOnUiThread {
        if (msg == null) status.visibility = View.GONE
        else { status.text = msg; status.visibility = View.VISIBLE }
    }

    private fun hideSystemUi() {
        @Suppress("DEPRECATION")
        window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
            View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
            View.SYSTEM_UI_FLAG_LAYOUT_STABLE or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
            View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) { super.onWindowFocusChanged(hasFocus); if (hasFocus) hideSystemUi() }

    override fun surfaceCreated(h: SurfaceHolder) {
        surface = h.surface
        val w = view.width.takeIf { it > 0 } ?: resources.displayMetrics.widthPixels
        val ht = view.height.takeIf { it > 0 } ?: resources.displayMetrics.heightPixels
        val t = Thread({ val (fw, fh) = fitToDecoder(w, ht); loop(fw, fh) }, "net").also { it.start() }
        worker = t
    }
    override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, ht: Int) {}
    override fun surfaceDestroyed(h: SurfaceHolder) {
        surface = null
        worker?.interrupt(); worker = null
    }

    /** Reduz (mantendo a proporção) até o decodificador H.264 do aparelho aceitar o tamanho. */
    private fun fitToDecoder(w0: Int, h0: Int): Pair<Int, Int> {
        val caps = try {
            MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC).let { c ->
                try { c.codecInfo.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC).videoCapabilities } finally { c.release() }
            }
        } catch (e: Exception) { null }
        var w = w0 and 1.inv(); var h = h0 and 1.inv()
        if (caps != null) {
            while (w > 320 && !caps.isSizeSupported(w, h)) {
                w = ((w * 0.95).toInt()) and 1.inv(); h = ((h * 0.95).toInt()) and 1.inv()
            }
        }
        Log.i(TAG, "monitor ${w}x$h (tela ${w0}x$h0)")
        return w to h
    }

    private fun loop(w: Int, h: Int) {
        val me = Thread.currentThread()
        while (!me.isInterrupted) {
            try {
                Socket().use { s ->
                    s.tcpNoDelay = true
                    s.connect(InetSocketAddress(host, PORT), 2000)
                    out = s.getOutputStream()
                    val refresh = (windowManager.defaultDisplay.refreshRate).toInt().coerceIn(30, 60)
                    s.getOutputStream().sendHello(w, h, refresh)
                    stream(DataInputStream(s.getInputStream().buffered(1 shl 16)))
                }
            } catch (e: InterruptedException) { return
            } catch (e: Exception) {
                Log.w(TAG, "conexão: $e")
                showStatus("Extra Display\n\nAguardando o computador…\n\nConecte o cabo USB e abra o\napp Extra Display no computador.")
            }
            out = null
            try { Thread.sleep(1000) } catch (e: InterruptedException) { return }
        }
    }

    private fun stream(inp: DataInputStream) {
        var codec: MediaCodec? = null
        var drain: Thread? = null
        var shown = false
        try {
            while (!Thread.currentThread().isInterrupted) {
                when (val m = inp.readMsg()) {
                    is Msg.Config -> {
                        val sf = surface ?: return
                        val fmt = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, m.width, m.height)
                        if (Build.VERSION.SDK_INT >= 30) fmt.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                        if (Build.VERSION.SDK_INT >= 23) fmt.setInteger(MediaFormat.KEY_PRIORITY, 0)
                        codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC).also {
                            it.configure(fmt, sf, null, 0); it.start()
                        }
                        // thread própria: exibe cada quadro assim que o decoder o libera (menor latência)
                        val dc = codec!!
                        drain = Thread({
                            val info = MediaCodec.BufferInfo()
                            try {
                                while (!Thread.currentThread().isInterrupted) {
                                    val o = dc.dequeueOutputBuffer(info, 10_000)
                                    if (o >= 0) dc.releaseOutputBuffer(o, true)
                                }
                            } catch (_: Exception) {}
                        }, "drain").also { it.start() }
                    }
                    is Msg.Video -> {
                        val c = codec ?: continue
                        if (!shown) { shown = true; showStatus(null) }
                        val i = c.dequeueInputBuffer(20_000)
                        if (i >= 0) {
                            val buf = c.getInputBuffer(i)!!
                            buf.clear(); buf.put(m.data)
                            c.queueInputBuffer(i, 0, m.data.size, m.ptsUs, if (m.key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
                        }
                    }
                    else -> {}
                }
            }
        } finally {
            showStatus("Extra Display\n\nConexão perdida. Reconectando…")
            drain?.interrupt(); try { drain?.join(500) } catch (_: Exception) {}
            try { codec?.stop() } catch (_: Exception) {}
            try { codec?.release() } catch (_: Exception) {}
        }
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        val o = out ?: return true
        val w = view.width.toFloat().coerceAtLeast(1f); val h = view.height.toFloat().coerceAtLeast(1f)
        fun send(idx: Int, action: Int) {
            val id = e.getPointerId(idx)
            val x = e.getX(idx) / w; val y = e.getY(idx) / h; val p = e.getPressure(idx)
            sender.execute { try { o.sendTouch(id, action, x, y, p) } catch (_: Exception) {} }
        }
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> send(e.actionIndex, TOUCH_DOWN)
            MotionEvent.ACTION_MOVE -> for (i in 0 until e.pointerCount) send(i, TOUCH_MOVE)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> send(e.actionIndex, TOUCH_UP)
            MotionEvent.ACTION_CANCEL -> for (i in 0 until e.pointerCount) send(i, TOUCH_UP)
        }
        return true
    }

    // Fila única para manter a ordem dos eventos (evita rede na thread de UI).
    private val sender = java.util.concurrent.Executors.newSingleThreadExecutor()

    override fun onDestroy() { sender.shutdownNow(); super.onDestroy() }

    companion object { const val TAG = "ExtraDisplay" }
}
