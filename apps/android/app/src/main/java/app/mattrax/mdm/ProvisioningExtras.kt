package app.mattrax.mdm

/**
 * Pure helper for the provisioning extras Android passes to a DPC. Kept free
 * of Android imports so unit tests can exercise the allow-list directly.
 */
object ProvisioningExtras {
    val KEYS: List<String> = listOf("server", "token", "ca", "mode")

    fun extract(values: Map<String?, String?>): Map<String, String> {
        val result = LinkedHashMap<String, String>()
        for (key in KEYS) {
            val value = values[key]
            if (value != null && value.isNotBlank()) {
                result[key] = value
            }
        }
        return result
    }
}
