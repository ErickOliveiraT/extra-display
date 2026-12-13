package dev.extradisplay

import java.io.DataInputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Espelha crates/protocol/src/lib.rs. */
const val PORT = 38500
const val TOUCH_DOWN = 0
const val TOUCH_MOVE = 1
const val TOUCH_UP = 2

sealed class Msg {
    class Config(val width: Int, val height: Int) : Msg()
    class Video(val ptsUs: Long, val key: Boolean, val data: ByteArray) : Msg()
    class Pong(val v: Long) : Msg()
    object Other : Msg()
}

private fun frame(type: Int, size: Int, fill: ByteBuffer.() -> Unit): ByteArray {
    val b = ByteBuffer.allocate(4 + 1 + size).order(ByteOrder.LITTLE_ENDIAN)
    b.putInt(1 + size); b.put(type.toByte()); b.fill()
    return b.array()
}

fun OutputStream.sendHello(w: Int, h: Int, refresh: Int) {
    write(frame(1, 12) { putInt(w); putInt(h); putInt(refresh) }); flush()
}

fun OutputStream.sendTouch(id: Int, action: Int, x: Float, y: Float, pressure: Float) {
    write(frame(4, 17) { putInt(id); put(action.toByte()); putFloat(x); putFloat(y); putFloat(pressure) }); flush()
}

fun DataInputStream.readMsg(): Msg {
    val hdr = ByteArray(4); readFully(hdr)
    val len = ByteBuffer.wrap(hdr).order(ByteOrder.LITTLE_ENDIAN).int
    require(len in 1..(16 shl 20)) { "frame inválido" }
    val body = ByteArray(len); readFully(body)
    val b = ByteBuffer.wrap(body).order(ByteOrder.LITTLE_ENDIAN)
    return when (b.get().toInt()) {
        2 -> Msg.Config(b.int, b.int)
        3 -> {
            val pts = b.long; val key = b.get().toInt() != 0
            val data = ByteArray(b.remaining()); b.get(data)
            Msg.Video(pts, key, data)
        }
        6 -> Msg.Pong(b.long)
        else -> Msg.Other
    }
}
