import { escapeHtml, headerValue } from "./emailTemplate.ts";

/**
 * Optional email for a new malware detection or an unhealthy endpoint agent.
 * The same signal is always available as a webhook; email is for operators who
 * want the notice without running a receiver.
 */

export type SecurityThreatEmailInput = {
  readonly tenantName: string;
  readonly deviceName: string;
  readonly deviceId: string;
  readonly threatName: string;
  readonly severity: string;
  readonly action: string;
  readonly occurredAt: Date | string;
  readonly product: string | null;
  readonly detail: string | null;
  readonly supportEmail?: string | null;
};

export type SecurityEmail = {
  readonly subject: string;
  readonly text: string;
  readonly html: string;
};

const formatDate = (value: Date | string): string => {
  const date = value instanceof Date ? value : new Date(value);

  return Number.isNaN(date.getTime()) ? String(value) : date.toISOString();
};

export const securityThreatEmail = (input: SecurityThreatEmailInput): SecurityEmail => {
  const tenantName = headerValue(input.tenantName) || "Mattrax";
  const deviceName = headerValue(input.deviceName);
  const threatName = headerValue(input.threatName);
  const occurredAt = formatDate(input.occurredAt);
  const subject = `[${tenantName}] ${input.severity} malware detection on ${deviceName}`.slice(
    0,
    200,
  );
  const lines = [
    `A ${input.severity} malware detection was reported on ${deviceName}.`,
    "",
    `Threat: ${threatName}`,
    `Action: ${input.action}`,
    `Product: ${input.product ?? "Unknown"}`,
    `Occurred: ${occurredAt}`,
    `Device: ${deviceName} (${input.deviceId})`,
  ];

  if (input.detail) lines.push(`Detail: ${input.detail}`);
  if (input.supportEmail) lines.push("", `Support: ${input.supportEmail}`);

  const html = `<p><strong>${escapeHtml(threatName)}</strong> was detected on ${escapeHtml(deviceName)}.</p>
<table role="presentation" cellpadding="0" cellspacing="0">
<tr><td>Severity</td><td>${escapeHtml(input.severity)}</td></tr>
<tr><td>Action</td><td>${escapeHtml(input.action)}</td></tr>
<tr><td>Product</td><td>${escapeHtml(input.product ?? "Unknown")}</td></tr>
<tr><td>Occurred</td><td>${escapeHtml(occurredAt)}</td></tr>
<tr><td>Device</td><td>${escapeHtml(deviceName)} (${escapeHtml(input.deviceId)})</td></tr>
</table>
${input.detail ? `<p>${escapeHtml(input.detail)}</p>` : ""}
${input.supportEmail ? `<p>Support: ${escapeHtml(input.supportEmail)}</p>` : ""}`;

  return { subject, text: lines.join("\n"), html };
};

export type SecurityAgentUnhealthyEmailInput = {
  readonly tenantName: string;
  readonly deviceName: string;
  readonly deviceId: string;
  readonly product: string;
  readonly posture: string;
  readonly detail: string;
  readonly lastCheckInAt: Date | null;
  readonly supportEmail?: string | null;
};

export const securityAgentUnhealthyEmail = (
  input: SecurityAgentUnhealthyEmailInput,
): SecurityEmail => {
  const tenantName = headerValue(input.tenantName) || "Mattrax";
  const deviceName = headerValue(input.deviceName);
  const product = headerValue(input.product) || "Endpoint protection";
  const lastCheckInAt = input.lastCheckInAt ? formatDate(input.lastCheckInAt) : "Never";
  const subject = `[${tenantName}] Endpoint protection needs attention on ${deviceName}`.slice(
    0,
    200,
  );
  const lines = [
    `${product} needs attention on ${deviceName}.`,
    "",
    `State: ${input.posture}`,
    `Detail: ${input.detail}`,
    `Last check-in: ${lastCheckInAt}`,
    `Device: ${deviceName} (${input.deviceId})`,
  ];

  if (input.supportEmail) lines.push("", `Support: ${input.supportEmail}`);

  const html = `<p><strong>${escapeHtml(product)}</strong> needs attention on ${escapeHtml(deviceName)}.</p>
<table role="presentation" cellpadding="0" cellspacing="0">
<tr><td>State</td><td>${escapeHtml(input.posture)}</td></tr>
<tr><td>Detail</td><td>${escapeHtml(input.detail)}</td></tr>
<tr><td>Last check-in</td><td>${escapeHtml(lastCheckInAt)}</td></tr>
<tr><td>Device</td><td>${escapeHtml(deviceName)} (${escapeHtml(input.deviceId)})</td></tr>
</table>
${input.supportEmail ? `<p>Support: ${escapeHtml(input.supportEmail)}</p>` : ""}`;

  return { subject, text: lines.join("\n"), html };
};
