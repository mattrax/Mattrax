package app.mattrax.mdm

import org.json.JSONObject

internal fun parseJsonObject(raw: String): JSONObject? =
    try { JSONObject(raw) } catch (_: Exception) { null }

internal fun firstString(obj: JSONObject, vararg keys: String): String? =
    keys.firstNotNullOfOrNull { key -> obj.optString(key, "").takeIf { it.isNotBlank() } }

internal fun errorJson(code: String, message: String, unsupported: Boolean? = null): String =
    JSONObject()
        .put("ok", false)
        .apply { if (unsupported != null) put("unsupported", unsupported) }
        .put("code", code)
        .put("message", message)
        .toString()
