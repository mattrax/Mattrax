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
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.delay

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
        listOf(
            it.tenantId ?: "",
            it.serverUrl ?: "",
            enrollment?.mode ?: mode,
            enrollment?.authorizationUrl ?: "",
        ).joinToString("|")
    }
    Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        Box(modifier = Modifier.fillMaxSize()) {
            if (model.busy) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth().align(Alignment.TopCenter))
            }
            when {
                snapshot.enrolled -> EnrolledScreen(
                    snapshot = snapshot,
                    onSyncNow = model::submitSyncNow,
                    onUnenroll = model::submitUnenroll,
                )
                discovery != null && (enrollment == null || confirmedDiscoveryKey != discoveryKey) -> DiscoveryScreen(
                    snapshot = snapshot,
                    discovery = discovery,
                    email = email,
                    mode = enrollment?.mode ?: mode,
                    fixedMode = enrollment?.let { it.mode ?: mode },
                    onEmailChange = { email = it },
                    onModeChange = { mode = it },
                    onConfirm = if (enrollment == null) {
                        { confirmEmail, confirmMode ->
                            email = confirmEmail
                            mode = confirmMode
                            model.submitEnrollEmail(confirmEmail, confirmMode)
                        }
                    } else {
                        { _, _ ->
                            confirmedDiscoveryKey = discoveryKey
                            email = ""
                        }
                    },
                )
                enrollment != null -> EnrollmentScreen(
                    snapshot = snapshot,
                    enrollment = enrollment,
                    onCallback = model::submitEnrollCallback,
                )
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

    model.pendingLink?.let { pending ->
        PendingLinkDialog(
            link = pending,
            onConfirm = model::confirmPendingLink,
            onDismiss = model::dismissPendingLink,
        )
    }
}

@Composable
private fun ScrollScreen(content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier.fillMaxSize().systemBarsPadding().verticalScroll(rememberScrollState()).padding(24.dp),
        content = content,
    )
}

@Composable
private fun SectionCard(content: @Composable ColumnScope.() -> Unit) {
    Card(Modifier.fillMaxWidth()) { Column(Modifier.padding(16.dp), content = content) }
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
        Spacer(Modifier.height(8.dp))
        Text("Set up device management", style = MaterialTheme.typography.titleMedium)
        Spacer(Modifier.height(16.dp))

        SectionCard {
            Text("Before you start", style = MaterialTheme.typography.titleSmall)
            Spacer(Modifier.height(6.dp))
            Text(
                "Android grants management privilege only through device owner or work profile provisioning. Device owner mode requires Android provisioning and a factory reset (QR code, zero-touch or managed Google Play); this app cannot make itself device owner. Work profile mode can be started through Android's provisioning flow where the platform permits.",
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        Spacer(Modifier.height(16.dp))

        EmailField(email, onEmailChange)
        Spacer(Modifier.height(16.dp))

        Text("Management mode", style = MaterialTheme.typography.titleSmall)
        ModeOptions(listOf("work_profile", "device_owner"), mode, onModeChange)
        Spacer(Modifier.height(16.dp))

        ActionButton(
            "Continue",
            onContinue,
            enabled = email.isNotBlank() && (mode == "work_profile" || mode == "device_owner"),
        )
        Spacer(Modifier.height(12.dp))
        Text("Enrollment emails use DNS discovery to find your organisation, then open a secure sign-in page.", style = MaterialTheme.typography.bodySmall)
        ErrorText(snapshot.lastError)
    }
}

@Composable
private fun EmailField(email: String, onEmailChange: (String) -> Unit) {
    OutlinedTextField(
        value = email,
        onValueChange = onEmailChange,
        label = { Text("Work email") },
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun ModeOptions(modes: List<String>, selected: String, onSelect: (String) -> Unit) {
    for (option in modes) {
        ModeOption(option, EnrollUriSummary.modeLabel(option).replaceFirstChar { it.uppercase() }, selected, onSelect)
    }
}

@Composable
private fun ActionButton(text: String, onClick: () -> Unit, enabled: Boolean = true, outlined: Boolean = false) {
    val modifier = Modifier.fillMaxWidth()
    if (outlined) OutlinedButton(onClick, enabled = enabled, modifier = modifier) { Text(text) }
    else Button(onClick, enabled = enabled, modifier = modifier) { Text(text) }
}

@Composable
private fun DiscoveryScreen(
    snapshot: Snapshot,
    discovery: DiscoveryUi,
    email: String,
    mode: String,
    fixedMode: String?,
    onEmailChange: (String) -> Unit,
    onModeChange: (String) -> Unit,
    onConfirm: (String, String) -> Unit,
) {
    val defaultModes = remember { listOf("work_profile", "device_owner") }
    val availableModes = remember(discovery, fixedMode) {
        when {
            fixedMode != null -> listOf(fixedMode)
            discovery.supportedModes.isEmpty() -> defaultModes
            else -> discovery.supportedModes.filter { it in defaultModes }
        }
    }
    val initialMode = listOfNotNull(fixedMode, discovery.selectedMode, mode)
        .firstOrNull { it in availableModes }
        ?: availableModes.firstOrNull()
        ?: "work_profile"
    var selectedMode by remember(discovery, availableModes, fixedMode) { mutableStateOf(initialMode) }
    val confirmEmail = discovery.email ?: email

    ScrollScreen {
        Text("Confirm your organisation", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Spacer(Modifier.height(12.dp))
        Text("Check the tenant and server below before continuing. Enrollment will only proceed after you approve it.", style = MaterialTheme.typography.bodyMedium)
        Spacer(Modifier.height(16.dp))

        SectionCard {
            InfoRow("Tenant", discovery.tenantName ?: discovery.tenantId ?: "Unknown")
            if (discovery.tenantName != null && discovery.tenantId != null) InfoRow("Tenant ID", discovery.tenantId)
            InfoRow("Server", discovery.serverUrl ?: "Unknown")
            discovery.domain?.let { InfoRow("Domain", it) }
            InfoRow("Mode", EnrollUriSummary.modeLabel(selectedMode))
        }
        Spacer(Modifier.height(16.dp))

        if (discovery.email != null) {
            Text("Email: " + discovery.email, style = MaterialTheme.typography.bodyMedium)
        } else if (fixedMode == null) {
            EmailField(email, onEmailChange)
        }
        Spacer(Modifier.height(16.dp))

        if (fixedMode == null) {
            Text("Confirm mode", style = MaterialTheme.typography.titleSmall)
            ModeOptions(availableModes, selectedMode) { selectedMode = it }
        }
        if (selectedMode == "device_owner" && "work_profile" in availableModes) {
            Text("Device owner requires Android provisioning and a factory reset (QR, zero-touch or managed Google Play).", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            Spacer(Modifier.height(8.dp))
        }
        Spacer(Modifier.height(16.dp))

        ActionButton(
            if (fixedMode != null) "Continue to sign in" else "Confirm and continue",
            { onConfirm(confirmEmail, selectedMode) },
            enabled = fixedMode != null || confirmEmail.isNotBlank(),
        )
        Spacer(Modifier.height(8.dp))
        Text(
            if (fixedMode != null) "No enrollment completes until you approve it in the sign-in page."
            else "Enrollment will only proceed after you approve the sign-in request.",
            style = MaterialTheme.typography.bodySmall,
        )
        ErrorText(snapshot.lastError)
    }
}

@Composable
private fun EnrollmentScreen(
    snapshot: Snapshot,
    enrollment: EnrollmentUi,
    onCallback: (String) -> Unit,
) {
    val authUrl = enrollment.authorizationUrl?.takeIf { it.startsWith("https://") }
    val context = LocalContext.current
    var callbackSent by remember(authUrl) { mutableStateOf(false) }
    val deliverCallback: (String) -> Unit = { url ->
        if (!callbackSent && EnrollUriInspector.isCallbackUri(url)) {
            callbackSent = true
            onCallback(url)
        }
    }

    Column(Modifier.fillMaxSize().systemBarsPadding().padding(20.dp)) {
        Text("Approve enrollment", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Spacer(Modifier.height(6.dp))
        Text(enrollment.status ?: "Waiting for approval in the sign-in flow.", style = MaterialTheme.typography.bodyMedium)
        enrollment.error?.let { ErrorText(it) }
        snapshot.lastError?.let { ErrorText(it) }
        Spacer(Modifier.height(12.dp))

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
            Spacer(Modifier.height(12.dp))
            ActionButton("Open in browser", { openAuthorizationInBrowser(context, authUrl) }, outlined = true)
            Text("If the embedded page is blocked, continue in your browser. The browser will return to Mattrax after approval.", style = MaterialTheme.typography.bodySmall)
        } else {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(vertical = 16.dp)) {
                CircularProgressIndicator(modifier = Modifier.size(28.dp))
                Spacer(Modifier.width(12.dp))
                Text("Preparing authorization...", style = MaterialTheme.typography.bodyMedium)
            }
            if (enrollment.authorizationUrl != null) {
                ErrorText("The authorization URL is not an HTTPS address.")
            }
        }
    }
}

private fun openAuthorizationInBrowser(context: Context, url: String) {
    val uri = Uri.parse(url)
    try {
        CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(context, uri)
        return
    } catch (_: Throwable) {
        // Fall back to a normal browser intent below.
    }
    try {
        context.startActivity(
            Intent(Intent.ACTION_VIEW, uri).apply {
                addCategory(Intent.CATEGORY_BROWSABLE)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            },
        )
    } catch (_: Throwable) {
        // No browser available; the WebView remains usable.
    }
}

@Composable
private fun EnrolledScreen(
    snapshot: Snapshot,
    onSyncNow: () -> Unit,
    onUnenroll: () -> Unit,
) {
    var showUnenrollConfirm by remember { mutableStateOf(false) }
    val declarations = snapshot.declarations.ifEmpty { snapshot.desired }

    ScrollScreen {
        Text("Device enrolled", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Spacer(Modifier.height(16.dp))

        SectionCard {
            InfoRow("Server", snapshot.serverUrl ?: "Unknown")
            InfoRow("Tenant", snapshot.tenantName ?: snapshot.tenantId ?: "Unknown")
            if (snapshot.tenantName != null && snapshot.tenantId != null) InfoRow("Tenant ID", snapshot.tenantId)
            InfoRow("Device ID", snapshot.deviceId ?: "Unknown")
            InfoRow("Mode", snapshot.mode?.let { EnrollUriSummary.modeLabel(it) } ?: "Unknown")
            InfoRow("Last sync", snapshot.lastSyncAt ?: "Never")
            if (snapshot.syncInProgress) InfoRow("Sync status", "Syncing...")
        }

        snapshot.lastError?.let { error ->
            Spacer(Modifier.height(12.dp))
            ErrorText(error)
        }

        snapshot.certificate?.let { certificate ->
            Spacer(Modifier.height(16.dp))
            SectionCard {
                Text("Device certificate", style = MaterialTheme.typography.titleSmall)
                Spacer(Modifier.height(8.dp))
                InfoRow("Key alias", certificate.alias ?: "Unknown")
                InfoRow("Backing", certificate.backing ?: "Unknown")
                InfoRow("Expires", certificate.expiresAt ?: "Unknown")
            }
        }

        Spacer(Modifier.height(16.dp))
        Text("Declarations (" + declarations.size + ")", style = MaterialTheme.typography.titleSmall)
        Spacer(Modifier.height(8.dp))
        if (declarations.isEmpty()) {
            Text("No declarations have been received yet.", style = MaterialTheme.typography.bodyMedium)
        } else {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(12.dp)) {
                    for ((index, declaration) in declarations.withIndex()) {
                        if (index > 0) HorizontalDivider(Modifier.padding(vertical = 8.dp))
                        DeclarationRow(declaration)
                    }
                }
            }
        }

        Spacer(Modifier.height(20.dp))
        ActionButton(if (snapshot.syncInProgress) "Syncing..." else "Sync now", onSyncNow, !snapshot.syncInProgress)
        Spacer(Modifier.height(10.dp))
        ActionButton(
            "Unenroll",
            { if (snapshot.userUnenrollAllowed) showUnenrollConfirm = true },
            snapshot.userUnenrollAllowed,
            outlined = true,
        )
        if (!snapshot.userUnenrollAllowed) {
            Spacer(Modifier.height(6.dp))
            Text("Unenroll is disabled by your administrator. Only the server can unenroll this device.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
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
    Column {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(10.dp).background(stateColor(declaration.state), RoundedCornerShape(5.dp)))
            Spacer(Modifier.width(8.dp))
            Text(declaration.id, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
            Spacer(Modifier.width(8.dp))
            Text(declaration.state, style = MaterialTheme.typography.labelMedium)
        }
        if (!declaration.error.isNullOrBlank()) {
            Spacer(Modifier.height(2.dp))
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
    Row(Modifier.padding(vertical = 3.dp)) {
        Text(label, style = MaterialTheme.typography.bodySmall, modifier = Modifier.width(96.dp))
        Text(value, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
    }
}

@Composable
private fun ModeOption(value: String, label: String, selected: String, onSelect: (String) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
        RadioButton(selected = selected == value, onClick = { onSelect(value) })
        Text(label, style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun ErrorText(error: String?) {
    if (error.isNullOrBlank()) return
    Spacer(Modifier.height(12.dp))
    Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
}

@Composable
private fun PendingLinkDialog(
    link: PendingLink,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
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
                    Text("This link contains a one-time administrator enrollment token. It will not be shown or logged.", style = MaterialTheme.typography.bodySmall)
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