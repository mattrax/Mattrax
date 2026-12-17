package app.mattrax.mdm

import android.content.Context
import android.net.ConnectivityManager
import android.net.DnsResolver
import android.net.NetworkCapabilities
import org.json.JSONArray
import org.json.JSONObject
import java.net.IDN
import java.net.InetAddress
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

object NetworkAdapter {
    private val HOSTNAME_PATTERN = Regex("^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$")

    fun networkState(context: Context): String {
        return try {
            val manager = context.getSystemService(ConnectivityManager::class.java)
            val network = manager?.activeNetwork
            val capabilities = if (network != null) manager?.getNetworkCapabilities(network) else null
            val online = capabilities?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true &&
                capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_SUSPENDED)
            val metered = capabilities != null &&
                !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
            JSONObject()
                .put("online", online)
                .put("metered", metered)
                .toString()
        } catch (_: Throwable) {
            JSONObject().put("online", false).put("metered", false).toString()
        }
    }

    fun dnsLookup(context: Context, rawName: String): String {
        val records = try {
            lookup(context, rawName)
        } catch (_: Throwable) {
            emptyList()
        }
        return JSONObject().put("records", JSONArray(records)).toString()
    }

    private fun lookup(context: Context, rawName: String): List<String> {
        val name = normalizeName(rawName) ?: return emptyList()
        val manager = context.getSystemService(ConnectivityManager::class.java)
        val network = manager?.activeNetwork
        val cnames = queryCnames(network, name)
        if (cnames.isNotEmpty()) return cnames
        val addresses: Array<InetAddress> = try {
            if (network != null) network.getAllByName(name) else InetAddress.getAllByName(name)
        } catch (_: Throwable) {
            emptyArray()
        }
        return addresses.mapNotNull { it.hostAddress }.distinct()
    }

    private fun normalizeName(rawName: String): String? {
        val trimmed = rawName.trim().trimEnd('.')
        if (trimmed.isEmpty() || trimmed.length > 253) return null
        return try {
            val ascii = IDN.toASCII(trimmed).lowercase()
            if (!HOSTNAME_PATTERN.matches(ascii)) return null
            ascii
        } catch (_: Exception) {
            null
        }
    }

    private fun queryCnames(network: android.net.Network?, name: String): List<String> {
        val executor = Executors.newSingleThreadExecutor()
        val latch = CountDownLatch(1)
        var response: ByteArray? = null
        var rcode = -1
        return try {
            DnsResolver.getInstance().rawQuery(
                network,
                name,
                DnsResolver.CLASS_IN,
                5, // TYPE_CNAME
                DnsResolver.FLAG_EMPTY,
                executor,
                null,
                object : DnsResolver.Callback<ByteArray> {
                    override fun onAnswer(answer: ByteArray, code: Int) {
                        response = answer
                        rcode = code
                        latch.countDown()
                    }

                    override fun onError(error: DnsResolver.DnsException) {
                        latch.countDown()
                    }
                },
            )
            latch.await(5, TimeUnit.SECONDS)
            val bytes = response
            if (rcode == 0 && bytes != null) DnsMessage.parseCnameTargets(bytes) else emptyList()
        } catch (_: Throwable) {
            emptyList()
        } finally {
            executor.shutdownNow()
        }
    }
}
