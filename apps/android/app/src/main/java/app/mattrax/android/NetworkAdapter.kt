package app.mattrax.android

import android.content.Context
import android.net.*
import org.json.JSONArray
import org.json.JSONObject
import java.net.IDN
import java.net.InetAddress
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

object NetworkAdapter {
    private val HOSTNAME_PATTERN = Regex("^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$")

    fun networkState(context: Context): String {
        val (online, metered) = try {
            val manager = context.getSystemService(ConnectivityManager::class.java)
            val caps = manager?.activeNetwork?.let { manager.getNetworkCapabilities(it) }
            val online = caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true &&
                caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_SUSPENDED)
            val metered = caps != null && !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
            online to metered
        } catch (_: Throwable) { false to false }
        return JSONObject().put("online", online).put("metered", metered).toString()
    }

    fun dnsLookup(context: Context, rawName: String): String {
        val records = try { lookup(context, rawName) } catch (_: Throwable) { emptyList() }
        return JSONObject().put("records", JSONArray(records)).toString()
    }

    private fun lookup(context: Context, rawName: String): List<String> {
        val name = normalizeName(rawName) ?: return emptyList()
        val network = context.getSystemService(ConnectivityManager::class.java)?.activeNetwork
        val cnames = queryCnames(network, name)
        if (cnames.isNotEmpty()) return cnames
        val addresses = try {
            network?.getAllByName(name) ?: InetAddress.getAllByName(name)
        } catch (_: Throwable) { emptyArray() }
        return addresses.mapNotNull { it.hostAddress }.distinct()
    }

    private fun normalizeName(rawName: String): String? {
        val trimmed = rawName.trim().trimEnd('.')
        if (trimmed.isEmpty() || trimmed.length > 253) return null
        return try {
            IDN.toASCII(trimmed).lowercase().takeIf { HOSTNAME_PATTERN.matches(it) }
        } catch (_: Exception) { null }
    }

    private fun queryCnames(network: Network?, name: String): List<String> {
        val executor = Executors.newSingleThreadExecutor()
        val result = CompletableFuture<ByteArray?>()
        return try {
            DnsResolver.getInstance().rawQuery(
                network, name, DnsResolver.CLASS_IN, 5, DnsResolver.FLAG_EMPTY, executor, null,
                object : DnsResolver.Callback<ByteArray> {
                    override fun onAnswer(answer: ByteArray, code: Int) { result.complete(if (code == 0) answer else null) }
                    override fun onError(error: DnsResolver.DnsException) { result.complete(null) }
                },
            )
            result.get(5, TimeUnit.SECONDS)?.let(DnsMessage::parseCnameTargets) ?: emptyList()
        } catch (_: Throwable) { emptyList() } finally { executor.shutdownNow() }
    }
}
