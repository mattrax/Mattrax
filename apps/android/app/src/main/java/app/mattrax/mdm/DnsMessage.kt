package app.mattrax.mdm

import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets

/** Minimal DNS wire-format helpers for CNAME lookups via Android's DnsResolver. */
object DnsMessage {
    private const val TYPE_CNAME = 5
    private const val CLASS_IN = 1

    fun buildQuery(name: String, type: Int = TYPE_CNAME): ByteArray {
        val labels = name.trimEnd('.').split('.').filter { it.isNotEmpty() }
        val out = ByteArrayOutputStream()
        fun u16(value: Int) {
            out.write((value shr 8) and 0xff)
            out.write(value and 0xff)
        }
        u16(0x4d54) // query id
        u16(0x0100) // standard query, recursion desired
        u16(1) // questions
        u16(0)
        u16(0)
        u16(0)
        for (label in labels) {
            val bytes = label.toByteArray(StandardCharsets.US_ASCII)
            out.write(bytes.size and 0xff)
            out.write(bytes)
        }
        out.write(0)
        u16(type)
        u16(CLASS_IN)
        return out.toByteArray()
    }

    fun parseCnameTargets(response: ByteArray): List<String> {
        if (response.size < 12) return emptyList()
        val questionCount = readU16(response, 4)
        val answerCount = readU16(response, 6)
        var offset = 12
        repeat(questionCount) {
            val decoded = decodeName(response, offset) ?: return emptyList()
            offset = decoded.second
            if (offset + 4 > response.size) return emptyList()
            offset += 4
        }
        val targets = ArrayList<String>()
        repeat(answerCount) {
            val decoded = decodeName(response, offset) ?: return emptyList()
            offset = decoded.second
            if (offset + 10 > response.size) return emptyList()
            val type = readU16(response, offset)
            val klass = readU16(response, offset + 2)
            val rdLength = readU16(response, offset + 8)
            val rdataStart = offset + 10
            if (rdataStart + rdLength > response.size) return emptyList()
            if (type == TYPE_CNAME && klass == CLASS_IN && rdLength > 0) {
                val target = decodeName(response, rdataStart) ?: return emptyList()
                if (target.first.isNotEmpty()) targets.add(target.first.lowercase())
            }
            offset = rdataStart + rdLength
        }
        return targets.distinct()
    }

    private fun readU16(data: ByteArray, offset: Int): Int =
        ((data[offset].toInt() and 0xff) shl 8) or (data[offset + 1].toInt() and 0xff)

    private fun decodeName(data: ByteArray, start: Int): Pair<String, Int>? {
        val labels = ArrayList<String>()
        var offset = start
        var nextOffset = -1
        var jumps = 0
        var guard = 0
        while (offset in data.indices && guard++ < 256) {
            val length = data[offset].toInt() and 0xff
            if (length == 0) {
                if (nextOffset < 0) nextOffset = offset + 1
                return labels.joinToString(".") to nextOffset
            }
            if ((length and 0xc0) == 0xc0) {
                if (offset + 1 >= data.size) return null
                val pointer = ((length and 0x3f) shl 8) or (data[offset + 1].toInt() and 0xff)
                if (nextOffset < 0) nextOffset = offset + 2
                if (pointer < 0 || pointer >= data.size) return null
                offset = pointer
                jumps++
                if (jumps > 32) return null
                continue
            }
            if ((length and 0xc0) != 0) return null
            if (offset + 1 + length > data.size) return null
            labels.add(String(data, offset + 1, length, StandardCharsets.UTF_8))
            offset += 1 + length
        }
        return null
    }
}
