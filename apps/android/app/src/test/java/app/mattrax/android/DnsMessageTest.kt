package app.mattrax.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream

class DnsMessageTest {
    @Test
    fun buildsAQueryWithQuestion() {
        val query = DnsMessage.buildQuery("androidenrollment.acme.example")
        assertTrue(query.size > 12)
        assertEquals(1, ((query[4].toInt() and 0xff) shl 8) or (query[5].toInt() and 0xff))
        val tail = query.takeLast(4).map { it.toInt() and 0xff }
        assertEquals(listOf(0, 5, 0, 1), tail)
    }

    @Test
    fun parsesCnameAnswer() {
        val out = ByteArrayOutputStream()
        out.u16(0x4d54); out.u16(0x8180); out.u16(0); out.u16(1); out.u16(0); out.u16(0)
        out.name("androidenrollment.acme.example")
        out.u16(5); out.u16(1)
        out.write(byteArrayOf(0, 0, 0, 60))
        val target = ByteArrayOutputStream().apply { name("acme.enroll.mattrax.app") }.toByteArray()
        out.u16(target.size)
        out.write(target)
        assertEquals(listOf("acme.enroll.mattrax.app"), DnsMessage.parseCnameTargets(out.toByteArray()))
    }

    private fun ByteArrayOutputStream.u16(value: Int) {
        write((value shr 8) and 0xff)
        write(value and 0xff)
    }

    private fun ByteArrayOutputStream.name(value: String) {
        for (label in value.split('.')) {
            val bytes = label.toByteArray(Charsets.US_ASCII)
            write(bytes.size)
            write(bytes)
        }
        write(0)
    }
}
