import { Effect } from "effect";
import { randomId, nowSeconds } from "./common";
import { MATTRAX_SENDER } from "./constants";
import { renderEmail } from "./email-layout";
import type { EmailContent } from "./email-layout";
import { LinkStore } from "./link-store";
import { Mailer } from "./platform";
import type { Mail } from "./platform";

/** One of the Worker's own emails. The audit event records the template and the provider's message ID, never the body. */
export const sendWorkerEmail = Effect.fn("email.sendWorkerEmail")(function* (template: string, mail: Mail) {
  const mailer = yield* Mailer;
  const links = yield* LinkStore;
  const messageId = yield* mailer.send(mail);
  yield* links.audit({
    id: yield* randomId("ae"),
    at: yield* nowSeconds,
    actor: "system",
    event: "email_sent",
    metadata: { template, outcome: messageId },
  });
  return messageId;
});

export const sendMail = (to: string, content: EmailContent) =>
  Effect.gen(function* () {
    const mailer = yield* Mailer;
    const rendered = renderEmail(content);
    yield* mailer.send({ to, subject: rendered.subject, text: rendered.text, html: rendered.html, from: MATTRAX_SENDER });
  }).pipe(Effect.orDie);

export const sendSignInCodeEmail = (to: string, code: string) =>
  sendMail(to, {
    subject: "Your Mattrax sign-in code",
    preview: "Use this code to sign in to Mattrax.",
    heading: "Your sign-in code",
    intro: ["Use this code to sign in to Mattrax."],
    code,
    body: ["It expires in 5 minutes and works up to 3 times. If you did not try to sign in, you can ignore this email."],
    footer: ["Mattrax does not ask for this code by phone or chat."],
  });

export const sendInvitationEmail = (to: string, input: { readonly organization: string; readonly inviter: string; readonly url: string }) =>
  sendMail(to, {
    subject: `Invitation to join ${input.organization} on Mattrax`,
    preview: `${input.inviter} invited you to ${input.organization}.`,
    heading: `Join ${input.organization}`,
    intro: [`${input.inviter} invited you to join ${input.organization} on Mattrax.`],
    body: ["Sign in with this email address to accept. The invitation expires after 48 hours."],
    action: { label: "Accept invitation", url: input.url },
    footer: ["If you were not expecting this invitation, you can ignore this email."],
  });

export const sendDeviceLimitEmail = (to: string, input: { readonly organization: string; readonly billingUrl: string; readonly devices: number }) =>
  sendMail(to, {
    subject: `${input.organization} is over the free Mattrax Cloud device limit`,
    preview: `${input.devices} billable devices. Add billing to keep managing them.`,
    heading: "Add billing for Mattrax Cloud",
    intro: [
      `${input.organization} has ${input.devices} devices on Mattrax Cloud, past the free tier of 5 per server.`,
      "Add billing to keep managing devices beyond the free tier.",
    ],
    action: { label: "Add billing", url: input.billingUrl },
    footer: ["You get this email at most once a month. Only owners and admins of the organisation receive it."],
  });

export const sendApnsExpiryEmail = (to: string, input: { readonly organization: string; readonly tenantName: string; readonly expiresOn: string; readonly url: string }) =>
  sendMail(to, {
    subject: `Apple push certificate for ${input.tenantName} expires ${input.expiresOn}`,
    preview: `Renew the APNs certificate for ${input.tenantName} before ${input.expiresOn}.`,
    heading: "Renew your Apple push certificate",
    intro: [`The Apple push certificate for ${input.tenantName} in ${input.organization} expires on ${input.expiresOn}.`],
    body: ["Devices stop receiving management commands when it expires. Renew it from the server's Apple settings."],
    action: { label: "Open server", url: input.url },
    footer: ["Mattrax sends this reminder 30 and 7 days before the certificate expires."],
  });
