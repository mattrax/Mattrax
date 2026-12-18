use services_backend::{LINK_STATE_DENIED, LINK_STATE_EXPIRED, LINK_STATE_PENDING, LinkRecord};
fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}
fn page_shell(title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"robots\" content=\"noindex, nofollow\">\n<title>{title}</title>\n<style>\n\
:root {{ color-scheme: light dark; font-family: system-ui, -apple-system, BlinkMacSystemFont, \"Segoe UI\", sans-serif; }}\n\
* {{ box-sizing: border-box; }}\n\
body {{ margin: 0; padding: 2rem 1rem; background: #f5f6f8; color: #171a1f; }}\n\
main {{ max-width: 40rem; margin: 0 auto; background: #fff; border: 1px solid #dfe3e8; border-radius: 12px; padding: 2rem; }}\n\
h1 {{ margin-top: 0; font-size: 1.5rem; }} h2 {{ font-size: 1.1rem; margin-top: 2rem; }} .lead {{ color: #4a5260; }}\n\
dl.details {{ display: grid; grid-template-columns: max-content 1fr; gap: 0.4rem 1rem; margin: 1.5rem 0; }}\n\
dl.details dt {{ font-weight: 600; }} dl.details dd {{ margin: 0; overflow-wrap: anywhere; }}\n\
code {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.9em; }}\n\
label {{ display: block; font-weight: 600; margin: 0.75rem 0 0.3rem; }}\n\
input[type=email], input[type=text] {{ width: 100%; padding: 0.6rem 0.75rem; border: 1px solid #b8c0cc; border-radius: 8px; font: inherit; }}\n\
label.consent {{ display: flex; gap: 0.5rem; align-items: flex-start; font-weight: 400; }} label.consent input {{ margin-top: 0.25rem; }}\n\
button {{ margin-top: 1rem; padding: 0.65rem 1rem; border: 0; border-radius: 8px; background: #155eef; color: #fff; font: inherit; font-weight: 600; cursor: pointer; }} button:disabled {{ opacity: 0.55; cursor: not-allowed; }}\n\
.turnstile-box {{ margin-top: 1rem; min-height: 65px; }} #status {{ margin-top: 1.25rem; min-height: 1.5rem; font-weight: 500; }} #status.error {{ color: #b42318; }} #status.success {{ color: #067647; }}\n\
.notice {{ padding: 1rem; border-radius: 8px; background: #f1f4f8; margin-top: 1.5rem; }} .notice.error {{ background: #fee4e2; color: #912018; }} [hidden] {{ display: none !important; }}\n\
@media (prefers-color-scheme: dark) {{ body {{ background: #0e1116; color: #edf0f5; }} main {{ background: #171c24; border-color: #2c3440; }} .lead {{ color: #a9b3c1; }} input[type=email], input[type=text] {{ background: #0e1116; color: #edf0f5; border-color: #465163; }} .notice {{ background: #222a35; }} .notice.error {{ background: #3b1a19; color: #ffb4ad; }} }}\n\
</style>\n</head>\n<body>\n{body}\n</body>\n</html>\n"
    )
}
pub fn render_message(title: &str, message: &str) -> String {
    let body = format!(
        "<main><h1>{}</h1><p class=\"lead\">{}</p></main>",
        escape_html(title),
        escape_html(message)
    );
    page_shell(&escape_html(title), &body)
}
pub fn render_link_page(link: &LinkRecord, turnstile_site_key: &str) -> String {
    let title = "Mattrax Apple Push certificate request";
    let (link_id, tenant, origin, fingerprint, site_key) = (
        escape_html(&link.id),
        escape_html(&link.tenant_name),
        escape_html(&link.server_origin),
        escape_html(&link.csr_sha256),
        escape_html(turnstile_site_key),
    );
    let state_section = match link.state.as_str() {
        LINK_STATE_PENDING => {
            let widget = if turnstile_site_key.is_empty() {
                "<p class=\"notice error\">Human verification is not configured for this service.</p>".to_string()
            } else {
                format!("<div class=\"cf-turnstile turnstile-box\" data-sitekey=\"{site_key}\" data-action=\"verify\"></div>")
            };
            format!(
                "<section id=\"email-step\">\n<h2>1. Verify your email</h2>\n<p>We will email you a 6-digit code. The code expires after 10 minutes.</p>\n\
<label for=\"email\">Email address</label>\n<input id=\"email\" name=\"email\" type=\"email\" autocomplete=\"email\" maxlength=\"254\" required>\n</section>\n\
<div class=\"turnstile-box\">\n{widget}\n<p class=\"lead\">Complete the human check before each step.</p>\n</div>\n<button id=\"send-code\" type=\"button\">Send code</button>\n\
<section id=\"code-step\" hidden>\n<h2>2. Enter the code</h2>\n<label for=\"code\">6-digit code</label>\n\
<input id=\"code\" name=\"code\" type=\"text\" inputmode=\"numeric\" autocomplete=\"one-time-code\" maxlength=\"6\" pattern=\"[0-9]{{6}}\" required>\n\
<button id=\"verify-code\" type=\"button\">Verify code</button>\n</section>\n<section id=\"approve-step\" hidden>\n<h2>3. Approve signing</h2>\n\
<p>Mattrax will sign the certificate request shown above. It can only be signed once.</p>\n\
<label class=\"consent\"><input id=\"consent\" type=\"checkbox\"> <span>I confirm I am authorised to request an Apple Push certificate for this organisation.</span></label>\n\
<button id=\"approve\" type=\"button\" disabled>Approve and sign</button>\n</section>\n<section id=\"signed-step\" hidden>\n\
<div class=\"notice success\"><strong>Request signed.</strong> You can close this page and return to your Mattrax command.</div>\n</section>\n"
            )
        }
        services_backend::LINK_STATE_SIGNED => {
            let email = link.verified_email.as_deref().map(|email| format!(" Verified by {}.", escape_html(email))).unwrap_or_default();
            format!("<div class=\"notice success\"><strong>This request has been signed.</strong>{email} You can close this page and return to your Mattrax command.</div>")
        }
        LINK_STATE_EXPIRED => "<div class=\"notice error\"><strong>This request has expired.</strong> Run the setup command again to create a new request.</div>".to_string(),
        LINK_STATE_DENIED => "<div class=\"notice error\"><strong>This request was denied.</strong></div>".to_string(),
        other => format!("<div class=\"notice\">This request is {}.</div>", escape_html(other)),
    };
    let body = format!(
        "<main id=\"link-root\" data-link-id=\"{link_id}\" data-site-key=\"{site_key}\" data-state=\"{state}\">\n<h1>{title}</h1>\n\
<p class=\"lead\">Review this request before approving it. Signing produces the certificate request plist you upload to Apple's Push Certificates Portal.</p>\n\
<dl class=\"details\">\n<dt>Tenant</dt><dd>{tenant}</dd>\n<dt>Server</dt><dd><code>{origin}</code></dd>\n\
<dt>CSR fingerprint</dt><dd><code>{fingerprint}</code></dd>\n</dl>\n{state_section}\n<div id=\"status\" role=\"status\" aria-live=\"polite\"></div>\n</main>\n\
<script src=\"https://challenges.cloudflare.com/turnstile/v0/api.js\" async defer></script>\n<script>\n\
(function () {{\n\
  var root = document.getElementById('link-root'); if (!root) return;\n\
  var linkId = root.dataset.linkId, siteKey = root.dataset.siteKey || '', statusEl = document.getElementById('status');\n\
  var emailStep = document.getElementById('email-step'), codeStep = document.getElementById('code-step');\n\
  var approveStep = document.getElementById('approve-step'), signedStep = document.getElementById('signed-step');\n\
  var emailEl = document.getElementById('email'), codeEl = document.getElementById('code'), consentEl = document.getElementById('consent');\n\
  var sendButton = document.getElementById('send-code'), verifyButton = document.getElementById('verify-code'), approveButton = document.getElementById('approve');\n\
  var sessionToken = null;\n\
  function showStatus(message, kind) {{ if (!statusEl) return; statusEl.textContent = message; statusEl.className = kind || ''; }}\n\
  function turnstileToken() {{ if (window.turnstile && typeof window.turnstile.getResponse === 'function') return window.turnstile.getResponse() || ''; return ''; }}\n\
  function resetTurnstile() {{ if (window.turnstile && siteKey && typeof window.turnstile.reset === 'function') {{ try {{ window.turnstile.reset(); }} catch (err) {{}} }} }}\n\
  async function post(path, body) {{\n\
    var response = await fetch('/v1/apns/links/' + encodeURIComponent(linkId) + path, {{ method: 'POST', headers: {{ 'content-type': 'application/json' }}, body: JSON.stringify(body) }});\n\
    var data = null; try {{ data = await response.json(); }} catch (err) {{}}\n\
    if (!response.ok) throw new Error(data && data.message ? data.message : 'Request failed. Try again.');\n\
    return data;\n\
  }}\n\
  if (sendButton && emailEl && emailStep) sendButton.addEventListener('click', async function () {{\n\
    sendButton.disabled = true; showStatus('Sending code...');\n\
    try {{ await post('/email', {{ email: emailEl.value, turnstile_token: turnstileToken() }}); if (codeStep) codeStep.hidden = false; showStatus('Code sent. Check your email.', 'success'); }}\n\
    catch (err) {{ showStatus(err.message || 'Request failed.', 'error'); }} finally {{ sendButton.disabled = false; resetTurnstile(); }}\n\
  }});\n\
  if (verifyButton && codeEl && codeStep) verifyButton.addEventListener('click', async function () {{\n\
    verifyButton.disabled = true; showStatus('Verifying...');\n\
    try {{\n\
      var data = await post('/verify', {{ email: emailEl.value, code: codeEl.value.trim(), turnstile_token: turnstileToken() }});\n\
      sessionToken = data.session_token; emailStep.hidden = true; codeStep.hidden = true; if (approveStep) approveStep.hidden = false;\n\
      showStatus('Email verified. Review the request and approve below.');\n\
    }} catch (err) {{ showStatus(err.message || 'Request failed.', 'error'); }} finally {{ verifyButton.disabled = false; resetTurnstile(); }}\n\
  }});\n\
  if (consentEl && approveButton) {{\n\
    consentEl.addEventListener('change', function () {{ approveButton.disabled = !consentEl.checked; }});\n\
    approveButton.addEventListener('click', async function () {{\n\
      if (!sessionToken) {{ showStatus('Verify your email first.', 'error'); return; }}\n\
      approveButton.disabled = true; showStatus('Signing request...');\n\
      try {{\n\
        await post('/approve', {{ session_token: sessionToken }}); sessionToken = null;\n\
        if (approveStep) approveStep.hidden = true; if (signedStep) signedStep.hidden = false;\n\
        showStatus('Request signed. You can return to your Mattrax command.', 'success');\n\
      }} catch (err) {{ showStatus(err.message || 'Request failed.', 'error'); approveButton.disabled = !consentEl.checked; }}\n\
    }});\n\
  }}\n\
}})();\n</script>\n",
        link_id = link_id,
        site_key = site_key,
        state = escape_html(&link.state),
        title = escape_html(title),
        tenant = tenant,
        origin = origin,
        fingerprint = fingerprint,
        state_section = state_section,
    );
    page_shell(&escape_html(title), &body)
}
