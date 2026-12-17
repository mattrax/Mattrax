package app.mattrax.mdm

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
        // Ends with QTYPE CNAME (5) and QCLASS IN (1)
        val tail = query.takeLast(4).map { it.toInt() and 0xff }
        assertEquals(listOf(0, 5, 0, 1), tail)
    }

    @Test
    fun parsesCnameAnswer() {
        val out = ByteArrayOutputStream()
        fun u16(value: Int) {
            out.write((value shr 8) and 0xff)
            out.write(value and 0xff)
        }
        fun name(value: String) {
            for (label in value.split('.')) {
                val bytes = label.toByteArray(Charsets.US_ASCII)
                out.write(bytes.size)
                out.write(bytes)
            }
            out.write(0)
        }
        // Header: id, flags, qd=0, an=1, ns=0, ar=0
        u16(0x4d54); u16(0x8180); u16(0); u16(1); u16(0); u16(0)
        // Answer owner as pointer to itself is invalid; use inline name.
        name("androidenrollment.acme.example")
        u16(5) // CNAME
        u16(1) // IN
        out.write(byteArrayOf(0, 0, 0, 60)) // TTL
        val target = ByteArrayOutputStream()
        for (label in "acme.enroll.mattrax.app".split('.')) {
            val bytes = label.toByteArray(Charsets.US_ASCII)
            target.write(bytes.size)
            target.write(bytes)
        }
        target.write(0)
        val targetBytes = target.toByteArray()
        u16(targetBytes.size)
        out.write(targetBytes)
        val targets = DnsMessage.parseCnameTargets(out.toByteArray())
        assertEquals(listOf("acme.enroll.mattrax.app"), targets)
    }
}
