package app.mattrax.mdm

/**
 * Pure helper for the provisioning extras Android passes to a DPC. Kept free
 * of Android imports so unit tests can exercise the allow-list directly.
 */
object ProvisioningExtras {
    val KEYS: List<String> = listOf("server", "token", "ca", "mode")

    fun extract(values: Map<String, String?>): Map<String, String> =
        KEYS.mapNotNull { key ->
            values[key]?.takeIf { it.isNotBlank() }?.let { key to it }
        }.toMap(LinkedHashMap())
}
