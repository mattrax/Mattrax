package app.mattrax.mdm
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.delay
private val MODES = listOf("work_profile", "device_owner")
private val LightColors = lightColorScheme(
    primary = Color(0xFF3F4EA8), onPrimary = Color.White, secondary = Color(0xFF58617A),
    background = Color(0xFFF8F7FF), surface = Color(0xFFF8F7FF), error = Color(0xFFBA1A1A),
)
private val DarkColors = darkColorScheme(
    primary = Color(0xFFBAC3FF), secondary = Color(0xFFC0C6DD),
    background = Color(0xFF121318), surface = Color(0xFF121318),
)
@Composable
fun MattraxTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) DarkColors else LightColors, content = content)
}
@Composable
fun MdmApp(model: MdmViewModel) {
    val snapshot = model.snapshot
    var email by rememberSaveable { mutableStateOf("") }
    var mode by rememberSaveable { mutableStateOf("work_profile") }
    var confirmedDiscoveryKey by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        model.onScreenOpened()
        while (true) {
            delay(1000)
            model.refresh()
        }
    }
    val discovery = snapshot.discovery
    val enrollment = snapshot.enrollmentInProgress
    val discoveryKey = discovery?.let {
        listOf(it.tenantId ?: "", it.serverUrl ?: "", enrollment?.mode ?: mode, enrollment?.authorizationUrl ?: "")
            .joinToString("|")
    }
    Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        Box(modifier = Modifier.fillMaxSize()) {
            if (model.busy) LinearProgressIndicator(Modifier.fillMaxWidth().align(Alignment.TopCenter))
            when {
                snapshot.enrolled -> EnrolledScreen(snapshot, model::submitSyncNow, model::submitUnenroll)
                discovery != null && (enrollment == null || confirmedDiscoveryKey != discoveryKey) -> DiscoveryScreen(
                    snapshot = snapshot,
                    discovery = discovery,
                    email = email,
                    mode = enrollment?.mode ?: mode,
                    fixedMode = enrollment?.let { it.mode ?: mode },
                    onEmailChange = { email = it },
                    onConfirm = if (enrollment == null) { confirmEmail, confirmMode ->
                        email = confirmEmail
                        mode = confirmMode
                        model.submitEnrollEmail(confirmEmail, confirmMode)
                    } else { _, _ ->
                        confirmedDiscoveryKey = discoveryKey
                        email = ""
                    },
                )
                enrollment != null -> EnrollmentScreen(snapshot, enrollment, model::submitEnrollCallback)
                else -> SetupScreen(
                    snapshot = snapshot,
                    email = email,
                    mode = mode,
                    onEmailChange = { email = it },
                    onModeChange = { mode = it },
                    onContinue = { model.submitEnrollEmail(email, mode) },
                )
            }
        }
    }
    model.pendingLink?.let { PendingLinkDialog(it, model::confirmPendingLink, model::dismissPendingLink) }
}
@Composable
private fun ScrollScreen(content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier.fillMaxSize().systemBarsPadding().verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        content = content,
    )
}
@Composable
private fun SectionCard(content: @Composable ColumnScope.() -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }
}
@Composable
private fun TenantInfo(name: String?, id: String?) {
    InfoRow("Tenant", name ?: id ?: "Unknown")
    if (name != null && id != null) InfoRow("Tenant ID", id)
}
@Composable
private fun SetupScreen(
    snapshot: Snapshot,
    email: String,
    mode: String,
    onEmailChange: (String) -> Unit,
    onModeChange: (String) -> Unit,
    onContinue: () -> Unit,
) {
    ScrollScreen {
        Text("Mattrax", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
        Text("Set up device management", style = MaterialTheme.typography.titleMedium)
        SectionCard {
            Text("Before you start", style = MaterialTheme.typography.titleSmall)
            Text(
                "Android grants management privilege only through device owner or work profile provisioning. Device owner mode requires Android provisioning and a factory reset (QR code, zero-touch or managed Google Play); this app cannot make itself device owner. Work profile mode can be started through Android's provisioning flow where the platform permits.",
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        EmailField(email, onEmailChange)
        Text("Management mode", style = MaterialTheme.typography.titleSmall)
        ModeOptions(MODES, mode, onModeChange)
        ActionButton("Continue", onContinue, enabled = email.isNotBlank() && mode in MODES)
        Text(
            "Enrollment emails use DNS discovery to find your organisation, then open a secure sign-in page.",
            style = MaterialTheme.typography.bodySmall,
        )
        ErrorText(snapshot.lastError)
    }
}
@Composable
private fun EmailField(email: String, onEmailChange: (String) -> Unit) {
    OutlinedTextField(
        value = email, onValueChange = onEmailChange, modifier = Modifier.fillMaxWidth(),
        label = { Text("Work email") }, singleLine = true,
    )
}
@Composable
private fun ModeOptions(modes: List<String>, selected: String, onSelect: (String) -> Unit) {
    for (option in modes) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
            RadioButton(selected = selected == option, onClick = { onSelect(option) })
            Text(
                EnrollUriSummary.modeLabel(option).replaceFirstChar { it.uppercase() },
                style = MaterialTheme.typography.bodyMedium,
            )
        }
    }
}
@Composable
private fun ActionButton(text: String, onClick: () -> Unit, enabled: Boolean = true, outlined: Boolean = false) {
    if (outlined) OutlinedButton(onClick, enabled = enabled, modifier = Modifier.fillMaxWidth()) { Text(text) }
    else Button(onClick, enabled = enabled, modifier = Modifier.fillMaxWidth()) { Text(text) }
}
@Composable
private fun DiscoveryScreen(
    snapshot: Snapshot,
    discovery: DiscoveryUi,
    email: String,
    mode: String,
    fixedMode: String?,
    onEmailChange: (String) -> Unit,
    onConfirm: (String, String) -> Unit,
) {
    val availableModes = when {
        fixedMode != null -> listOf(fixedMode)
        discovery.supportedModes.isEmpty() -> MODES
        else -> discovery.supportedModes.filter { it in MODES }
    }
    val initialMode = listOfNotNull(fixedMode, discovery.selectedMode, mode)
        .firstOrNull { it in availableModes } ?: availableModes.firstOrNull() ?: "work_profile"
    var selectedMode by remember(discovery, fixedMode) { mutableStateOf(initialMode) }
    val confirmEmail = discovery.email ?: email
    ScrollScreen {
        Text("Confirm your organisation", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text(
            "Check the tenant and server below before continuing. Enrollment will only proceed after you approve it.",
            style = MaterialTheme.typography.bodyMedium,
        )
        SectionCard {
            TenantInfo(discovery.tenantName, discovery.tenantId)
            InfoRow("Server", discovery.serverUrl ?: "Unknown")
            discovery.domain?.let { InfoRow("Domain", it) }
            InfoRow("Mode", EnrollUriSummary.modeLabel(selectedMode))
        }
        if (discovery.email != null) Text("Email: " + discovery.email, style = MaterialTheme.typography.bodyMedium)
        else if (fixedMode == null) EmailField(email, onEmailChange)
        if (fixedMode == null) {
            Text("Confirm mode", style = MaterialTheme.typography.titleSmall)
            ModeOptions(availableModes, selectedMode) { selectedMode = it }
        }
        if (selectedMode == "device_owner" && "work_profile" in availableModes) {
            Text(
                "Device owner requires Android provisioning and a factory reset (QR, zero-touch or managed Google Play).",
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error,
            )
        }
        ActionButton(
            if (fixedMode != null) "Continue to sign in" else "Confirm and continue",
            { onConfirm(confirmEmail, selectedMode) },
            enabled = fixedMode != null || confirmEmail.isNotBlank(),
        )
        Text(
            if (fixedMode != null) "No enrollment completes until you approve it in the sign-in page."
            else "Enrollment will only proceed after you approve the sign-in request.",
            style = MaterialTheme.typography.bodySmall,
        )
        ErrorText(snapshot.lastError)
    }
}
@Composable
private fun EnrollmentScreen(snapshot: Snapshot, enrollment: EnrollmentUi, onCallback: (String) -> Unit) {
    val authUrl = enrollment.authorizationUrl?.takeIf { it.startsWith("https://") }
    val context = LocalContext.current
    var callbackSent by remember(authUrl) { mutableStateOf(false) }
    val deliverCallback: (String) -> Unit = { url ->
        if (!callbackSent && EnrollUriInspector.isCallbackUri(url)) {
            callbackSent = true
            onCallback(url)
        }
    }
    Column(
        Modifier.fillMaxSize().systemBarsPadding().padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Approve enrollment", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text(enrollment.status ?: "Waiting for approval in the sign-in flow.", style = MaterialTheme.typography.bodyMedium)
        enrollment.error?.let { ErrorText(it) }
        snapshot.lastError?.let { ErrorText(it) }
        if (authUrl != null) {
            AndroidView(
                modifier = Modifier.fillMaxWidth().weight(1f),
                factory = { webContext ->
                    WebView(webContext).apply {
                        settings.javaScriptEnabled = true
                        settings.domStorageEnabled = true
                        settings.allowFileAccess = false
                        settings.allowContentAccess = false
                        settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                        settings.javaScriptCanOpenWindowsAutomatically = false
                        webViewClient = object : WebViewClient() {
                            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                                val url = request.url.toString()
                                if (!EnrollUriInspector.isCallbackUri(url)) return false
                                deliverCallback(url)
                                return true
                            }
                            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                                if (EnrollUriInspector.isCallbackUri(url)) {
                                    view.stopLoading()
                                    deliverCallback(url)
                                }
                            }
                        }
                        tag = ""
                    }
                },
                update = { webView ->
                    if (webView.tag != authUrl) {
                        webView.tag = authUrl
                        webView.loadUrl(authUrl)
                    }
                },
            )
            ActionButton("Open in browser", { openAuthorizationInBrowser(context, authUrl) }, outlined = true)
            Text(
                "If the embedded page is blocked, continue in your browser. The browser will return to Mattrax after approval.",
                style = MaterialTheme.typography.bodySmall,
            )
        } else {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(vertical = 16.dp)) {
                CircularProgressIndicator(modifier = Modifier.size(28.dp))
                Spacer(Modifier.width(12.dp))
                Text("Preparing authorization...", style = MaterialTheme.typography.bodyMedium)
            }
            if (enrollment.authorizationUrl != null) ErrorText("The authorization URL is not an HTTPS address.")
        }
    }
}
private fun openAuthorizationInBrowser(context: Context, url: String) {
    val uri = Uri.parse(url)
    runCatching { CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(context, uri) }.onFailure {
        runCatching {
            context.startActivity(
                Intent(Intent.ACTION_VIEW, uri).apply {
                    addCategory(Intent.CATEGORY_BROWSABLE)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                },
            )
        }
    }
}
@Composable
private fun EnrolledScreen(snapshot: Snapshot, onSyncNow: () -> Unit, onUnenroll: () -> Unit) {
    var showUnenrollConfirm by remember { mutableStateOf(false) }
    val declarations = snapshot.declarations.ifEmpty { snapshot.desired }
    ScrollScreen {
        Text("Device enrolled", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        SectionCard {
            InfoRow("Server", snapshot.serverUrl ?: "Unknown")
            TenantInfo(snapshot.tenantName, snapshot.tenantId)
            InfoRow("Device ID", snapshot.deviceId ?: "Unknown")
            InfoRow("Mode", snapshot.mode?.let { EnrollUriSummary.modeLabel(it) } ?: "Unknown")
            InfoRow("Last sync", snapshot.lastSyncAt ?: "Never")
            if (snapshot.syncInProgress) InfoRow("Sync status", "Syncing...")
        }
        snapshot.lastError?.let { ErrorText(it) }
        snapshot.certificate?.let { certificate ->
            SectionCard {
                Text("Device certificate", style = MaterialTheme.typography.titleSmall)
                InfoRow("Key alias", certificate.alias ?: "Unknown")
                InfoRow("Backing", certificate.backing ?: "Unknown")
                InfoRow("Expires", certificate.expiresAt ?: "Unknown")
            }
        }
        Text("Declarations (" + declarations.size + ")", style = MaterialTheme.typography.titleSmall)
        if (declarations.isEmpty()) {
            Text("No declarations have been received yet.", style = MaterialTheme.typography.bodyMedium)
        } else {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for ((index, declaration) in declarations.withIndex()) {
                        if (index > 0) HorizontalDivider()
                        DeclarationRow(declaration)
                    }
                }
            }
        }
        ActionButton(if (snapshot.syncInProgress) "Syncing..." else "Sync now", onSyncNow, !snapshot.syncInProgress)
        ActionButton(
            "Unenroll", { if (snapshot.userUnenrollAllowed) showUnenrollConfirm = true },
            snapshot.userUnenrollAllowed, outlined = true,
        )
        if (!snapshot.userUnenrollAllowed) {
            Text(
                "Unenroll is disabled by your administrator. Only the server can unenroll this device.",
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error,
            )
        }
    }
    if (showUnenrollConfirm) {
        AlertDialog(
            onDismissRequest = { showUnenrollConfirm = false },
            title = { Text("Unenroll this device?") },
            text = {
                Text("Mattrax will release managed settings and remove this device from management. Your organisation will need to enroll it again to manage it.")
            },
            confirmButton = {
                TextButton(onClick = { showUnenrollConfirm = false; onUnenroll() }) { Text("Unenroll") }
            },
            dismissButton = { TextButton(onClick = { showUnenrollConfirm = false }) { Text("Cancel") } },
        )
    }
}
@Composable
private fun DeclarationRow(declaration: DeclarationUi) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(10.dp).background(stateColor(declaration.state), RoundedCornerShape(5.dp)))
            Spacer(Modifier.width(8.dp))
            Text(declaration.id, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
            Spacer(Modifier.width(8.dp))
            Text(declaration.state, style = MaterialTheme.typography.labelMedium)
        }
        if (!declaration.error.isNullOrBlank()) {
            Text(declaration.error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        }
    }
}
private fun stateColor(state: String): Color = when (state) {
    "applied" -> Color(0xFF2E7D32)
    "active" -> Color(0xFF1565C0)
    "inactive", "released" -> Color(0xFF757575)
    "failed" -> Color(0xFFBA1A1A)
    "unsupported" -> Color(0xFFB26A00)
    else -> Color(0xFF757575)
}
@Composable
private fun InfoRow(label: String, value: String) {
    Row {
        Text(label, style = MaterialTheme.typography.bodySmall, modifier = Modifier.width(96.dp))
        Text(value, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
    }
}
@Composable
private fun ErrorText(error: String?) {
    if (!error.isNullOrBlank()) {
        Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    }
}
@Composable
private fun PendingLinkDialog(link: PendingLink, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Confirm enrollment link") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(link.summary.display, style = MaterialTheme.typography.bodyMedium)
                link.summary.server?.let { Text("Server: " + it) }
                link.summary.email?.let { Text("Email: " + it) }
                link.summary.mode?.let { Text("Mode: " + EnrollUriSummary.modeLabel(it)) }
                if (link.summary.kind == EnrollUriSummary.Kind.TOKEN) {
                    Text(
                        "This link contains a one-time administrator enrollment token. It will not be shown or logged.",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                link.summary.reason?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
                Text("Only continue if you trust this link and the server it names.", style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = { TextButton(onClick = onConfirm) { Text("Continue") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
