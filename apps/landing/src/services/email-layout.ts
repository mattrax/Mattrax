/**
 * The one layout every Services email uses, as HTML and plain text. Tenant
 * names and origins are chosen by whoever runs the server, so all text is
 * escaped and only our own URLs become links.
 */

export interface EmailNotice {
  readonly title: string;
  readonly body: string;
}

export interface EmailContent {
  readonly subject: string;
  /** The inbox preview line. */
  readonly preview: string;
  readonly heading: string;
  /** Paragraphs above the code. */
  readonly intro: readonly string[];
  /** A one-time code, shown large. */
  readonly code?: string;
  /** Paragraphs below the code. */
  readonly body?: readonly string[];
  /** A button to one of our own pages. Never a tenant-supplied URL. */
  readonly action?: { readonly label: string; readonly url: string };
  /** Shown above everything else, such as who the email is really from. */
  readonly notice?: EmailNotice;
  /** Small print under the card. */
  readonly footer: readonly string[];
}

export interface RenderedEmail {
  readonly subject: string;
  readonly text: string;
  readonly html: string;
}

const escape = (value: string) =>
  value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;").replaceAll("'", "&#39;");

const FONT = "-apple-system,BlinkMacSystemFont,'Segoe UI',Helvetica,Arial,sans-serif";
const MONO = "ui-monospace,SFMono-Regular,Menlo,Consolas,monospace";

const paragraph = (text: string, style = "") =>
  `<p style="margin:0 0 16px;font-size:15px;line-height:24px;color:#3f3f3a;${style}">${escape(text)}</p>`;

function htmlFor(content: EmailContent): string {
  const notice = content.notice
    ? `<tr><td style="padding:0 0 16px">
        <table role="presentation" width="100%" cellpadding="0" cellspacing="0" class="notice" style="background:#fff8eb;border:1px solid #f1dcb4;border-radius:10px">
          <tr><td style="padding:14px 18px;font-family:${FONT}">
            <p class="notice-title" style="margin:0 0 4px;font-size:13px;line-height:20px;font-weight:600;color:#8a5a00">${escape(content.notice.title)}</p>
            <p class="notice-body" style="margin:0;font-size:13px;line-height:20px;color:#5c4a26">${escape(content.notice.body)}</p>
          </td></tr>
        </table>
      </td></tr>`
    : "";
  const code = content.code
    ? `<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="margin:8px 0 24px">
        <tr><td align="center" class="code" style="background:#f6f6f3;border:1px solid #e5e5df;border-radius:10px;padding:20px 12px;font-family:${MONO};font-size:32px;line-height:40px;font-weight:600;letter-spacing:6px;color:#141413">${escape(content.code)}</td></tr>
      </table>`
    : "";
  const action = content.action
    ? `<table role="presentation" cellpadding="0" cellspacing="0" style="margin:8px 0 24px">
        <tr><td style="border-radius:8px;background:#141413"><a href="${escape(content.action.url)}" style="display:inline-block;padding:11px 20px;font-family:${FONT};font-size:14px;font-weight:600;color:#ffffff;text-decoration:none">${escape(content.action.label)}</a></td></tr>
      </table>`
    : "";

  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="supported-color-schemes" content="light dark">
<title>${escape(content.subject)}</title>
<style>
  @media (prefers-color-scheme: dark) {
    body, .page { background:#111110 !important; }
    .card { background:#1b1b19 !important; border-color:#2e2e2b !important; }
    .card p, .card h1 { color:#d8d8d2 !important; }
    .card h1, .wordmark { color:#f4f4f0 !important; }
    .code { background:#111110 !important; border-color:#2e2e2b !important; color:#f4f4f0 !important; }
    .notice { background:#2a2214 !important; border-color:#4d3c1c !important; }
    .notice-title { color:#f0c46b !important; }
    .notice-body { color:#e6d6b5 !important; }
    .footer p { color:#8a8a84 !important; }
  }
</style>
</head>
<body style="margin:0;padding:0;background:#f6f6f3">
<div style="display:none;max-height:0;overflow:hidden;opacity:0">${escape(content.preview)}&#8199;&#65279;&#847;&#8199;&#65279;&#847;&#8199;&#65279;&#847;</div>
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" class="page" style="background:#f6f6f3">
  <tr><td align="center" style="padding:32px 16px">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:480px">
      ${notice}
      <tr><td class="card" style="background:#ffffff;border:1px solid #e5e5df;border-radius:12px;padding:32px;font-family:${FONT}">
        <p class="wordmark" style="margin:0 0 28px;font-size:15px;line-height:20px;font-weight:800;letter-spacing:1.5px;color:#141413">MATTRAX</p>
        <h1 style="margin:0 0 12px;font-size:22px;line-height:30px;font-weight:600;letter-spacing:-0.2px;color:#141413">${escape(content.heading)}</h1>
        ${content.intro.map((text) => paragraph(text)).join("")}
        ${code}
        ${action}
        ${(content.body ?? []).map((text) => paragraph(text, "font-size:14px;line-height:22px;color:#6b6b66")).join("")}
      </td></tr>
      <tr><td class="footer" style="padding:20px 8px 0;font-family:${FONT}">
        ${content.footer.map((text) => `<p style="margin:0 0 6px;font-size:12px;line-height:18px;color:#8a8a84;text-align:center">${escape(text)}</p>`).join("")}
      </td></tr>
    </table>
  </td></tr>
</table>
</body>
</html>`;
}

function textFor(content: EmailContent): string {
  const blocks: string[] = [];
  if (content.notice) blocks.push(`${content.notice.title.toUpperCase()}\n${content.notice.body}`);
  blocks.push(content.heading, ...content.intro);
  if (content.code) blocks.push(content.code);
  if (content.action) blocks.push(`${content.action.label}: ${content.action.url}`);
  blocks.push(...(content.body ?? []), "--", content.footer.join("\n"));
  return `${blocks.join("\n\n")}\n`;
}

export function renderEmail(content: EmailContent): RenderedEmail {
  return { subject: content.subject, text: textFor(content), html: htmlFor(content) };
}