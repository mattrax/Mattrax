package app.mattrax.android
import android.Manifest
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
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
        // Keep content clear of the status bar, display cutout and navigation bar.
        Box(modifier = Modifier.fillMaxSize().safeDrawingPadding()) {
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
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp),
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
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 20.dp),
    ) {
        Image(
            painter = painterResource(
                if (isSystemInDarkTheme()) R.drawable.brand_mattrax_white else R.drawable.brand_mattrax,
            ),
            contentDescription = "Mattrax",
            contentScale = ContentScale.Fit,
            modifier = Modifier
                .width(176.dp)
                .height(27.dp),
        )
        Spacer(Modifier.height(32.dp))
        Text(
            "Set up this device",
            style = MaterialTheme.typography.headlineMedium,
            fontWeight = FontWeight.SemiBold,
        )
        Spacer(Modifier.height(8.dp))
        Text(
            "Enter your work email to connect this device to your organisation.",
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.height(28.dp))

        EmailField(email, onEmailChange)
        Spacer(Modifier.height(28.dp))

        Text(
            "How will this device be used?",
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
        )
        Spacer(Modifier.height(12.dp))
        for (option in MODES) {
            ModeCard(
                value = option,
                title = modeTitle(option),
                description = modeDescription(option),
                selected = mode == option,
                onSelect = onModeChange,
            )
            if (option != MODES.last()) Spacer(Modifier.height(12.dp))
        }
        Spacer(Modifier.height(28.dp))

        snapshot.lastError?.let { code ->
            ErrorBanner(code, snapshot.lastErrorDetail)
            Spacer(Modifier.height(16.dp))
        }

        Button(
            onClick = onContinue,
            enabled = email.isNotBlank() && mode in MODES,
            modifier = Modifier
                .fillMaxWidth()
                .height(52.dp),
        ) {
            Text("Continue", style = MaterialTheme.typography.titleMedium)
        }
    }
}
@Composable
private fun EmailField(email: String, onEmailChange: (String) -> Unit) {
    OutlinedTextField(
        value = email,
        onValueChange = onEmailChange,
        modifier = Modifier.fillMaxWidth(),
        label = { Text("Work email") },
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email),
    )
}
@Composable
private fun ModeCard(
    value: String,
    title: String,
    description: String,
    selected: Boolean,
    onSelect: (String) -> Unit,
) {
    val shape = RoundedCornerShape(16.dp)
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .selectable(
                selected = selected,
                role = Role.RadioButton,
                onClick = { onSelect(value) },
            ),
        shape = shape,
        color = if (selected) {
            MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.35f)
        } else {
            MaterialTheme.colorScheme.surface
        },
        border = BorderStroke(
            width = if (selected) 2.dp else 1.dp,
            color = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
        ),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 14.dp),
            verticalAlignment = Alignment.Top,
        ) {
            RadioButton(
                selected = selected,
                onClick = null,
            )
            Spacer(Modifier.width(8.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    title,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}
private fun modeTitle(mode: String): String = when (mode) {
    "device_owner" -> "Company-owned device"
    else -> "Work profile"
}
private fun modeDescription(mode: String): String = when (mode) {
    "device_owner" ->
        "For a phone provided by your organisation. Mattrax manages the whole device. " +
            "Setup will factory reset the device, erasing all data."
    else ->
        "For a phone you also use personally. Work apps and data stay separate, and Mattrax only manages the work side."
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
        Text("Is this your organisation?", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text(
            "Check the details below. You'll approve the connection after signing in.",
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
            Text(
                "How will this device be used?",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
            for (option in availableModes) {
                ModeCard(
                    value = option,
                    title = modeTitle(option),
                    description = modeDescription(option),
                    selected = selectedMode == option,
                    onSelect = { selectedMode = it },
                )
            }
        }
        snapshot.lastError?.let { code -> ErrorBanner(code, snapshot.lastErrorDetail) }
        ActionButton(
            "Continue to sign in",
            { onConfirm(confirmEmail, selectedMode) },
            enabled = fixedMode != null || confirmEmail.isNotBlank(),
        )
        Text(
            "Nothing changes until you approve the connection after signing in.",
            style = MaterialTheme.typography.bodySmall,
        )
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
        Modifier.fillMaxSize().padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Approve enrollment", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text(enrollment.status ?: "Waiting for approval in the sign-in flow.", style = MaterialTheme.typography.bodyMedium)
        enrollment.error?.let { ErrorBanner(it) }
        snapshot.lastError?.let { ErrorBanner(it, snapshot.lastErrorDetail) }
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
            if (enrollment.authorizationUrl != null) {
                ErrorBanner("invalid_url", "The authorization URL is not an HTTPS address.")
            }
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
        snapshot.lastError?.let { ErrorBanner(it, snapshot.lastErrorDetail) }
        NotificationPermissionCard()
        SectionCard {
            InfoRow("Server", snapshot.serverUrl ?: "Unknown")
            TenantInfo(snapshot.tenantName, snapshot.tenantId)
            InfoRow("Device ID", snapshot.deviceId ?: "Unknown")
            InfoRow("Mode", snapshot.mode?.let { EnrollUriSummary.modeLabel(it) } ?: "Unknown")
            InfoRow("Last sync", snapshot.lastSyncAt ?: "Never")
            if (snapshot.syncInProgress) InfoRow("Sync status", "Syncing...")
        }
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
private fun NotificationPermissionCard() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var granted by remember { mutableStateOf(NotificationAdapter.canPostNotifications(context)) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        granted = it
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                granted = NotificationAdapter.canPostNotifications(context)
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    if (granted) return
    SectionCard {
        Text("Turn on notifications", style = MaterialTheme.typography.titleSmall)
        Text(
            "Mattrax shows its ongoing device management status and messages from your administrator as notifications. " +
                "You can change this later in Android settings.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        ActionButton("Allow notifications", { launcher.launch(Manifest.permission.POST_NOTIFICATIONS) })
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
            ErrorBanner(declaration.error, compact = true, modifier = Modifier.padding(top = 4.dp))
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
private fun ErrorBanner(
    code: String?,
    detail: String? = null,
    compact: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val copy = UserErrors.describe(code, detail) ?: return
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(if (compact) 10.dp else 14.dp),
        color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.55f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.25f)),
    ) {
        val text = @Composable {
            Text(
                copy.title,
                style = if (compact) MaterialTheme.typography.bodySmall else MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            Text(
                copy.message,
                style = if (compact) MaterialTheme.typography.labelSmall else MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            HorizontalDivider(
                modifier = Modifier.padding(top = 2.dp),
                color = MaterialTheme.colorScheme.error.copy(alpha = 0.18f),
            )
            Text(
                copy.supportText,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onErrorContainer.copy(alpha = 0.78f),
            )
        }
        if (compact) {
            Column(
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(3.dp),
                content = { text() },
            )
        } else {
            Row(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Box(
                    modifier = Modifier
                        .padding(top = 1.dp)
                        .size(24.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.error),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        "!",
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.Bold,
                        color = MaterialTheme.colorScheme.onError,
                    )
                }
                Spacer(Modifier.width(12.dp))
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                    content = { text() },
                )
            }
        }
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
