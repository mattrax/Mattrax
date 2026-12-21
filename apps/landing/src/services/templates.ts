/**
 * Tenant email templates. Templates live in code; Services stores only the
 * template ID and redacted metadata. A breaking change to a template's
 * params needs a new template ID.
 *
 * The tenant name only ever appears in the body: tenants choose their own
 * names, and a name in the subject or sender would let someone send
 * "PayPal Security" mail from our domain.
 *
 * Mail for self-hosted servers comes from a separate sender and opens with a
 * notice that a server Mattrax does not run sent it, so it is never mistaken
 * for Mattrax's own mail. Mattrax Cloud tenants send as Mattrax.
 */
import { Option, Schema } from "effect";
import { MATTRAX_SENDER, OPERATOR_EMAIL, SELF_HOSTED_SENDER } from "./constants";
import { renderEmail } from "./email-layout";
import type { EmailContent } from "./email-layout";
import type { Sender } from "./platform";

export interface TemplateContext {
  readonly tenantName: string;
  readonly serverOrigin: string;
  /** A Mattrax Cloud tenant rather than a self-hosted server. */
  readonly hosted: boolean;
}

type TemplateEmail = Pick<EmailContent, "subject" | "preview" | "heading" | "intro" | "code" | "body">;

interface Template<P> {
  readonly params: Schema.Decoder<P>;
  readonly render: (params: P, context: TemplateContext & { readonly host: string }) => TemplateEmail;
}

const define = <P>(template: Template<P>) => template;

const isoDate = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 10);

const hostOf = (origin: string) => {
  try {
    return new URL(origin).host;
  } catch {
    return origin;
  }
};

export const TEMPLATES = {
  login_code: define({
    params: Schema.Struct({
      /** The code the person types into their Mattrax server. */
      code: Schema.String.check(Schema.isPattern(/^[A-Za-z0-9-]{4,16}$/)),
    }),
    render: ({ code }, { tenantName, host, hosted }) => ({
      subject: hosted ? "Your Mattrax sign-in code" : "Your sign-in code for a self-hosted Mattrax server",
      preview: `Use this code to sign in to ${tenantName}.`,
      heading: "Your sign-in code",
      intro: [`Use this code to sign in to ${tenantName} at ${host}.`],
      code,
      body: ["It expires soon and works once. If you did not try to sign in, you can ignore this email."],
    }),
  }),
  cloud_device_limit: define({
    params: Schema.Struct({
      /** Number of distinct active devices in the current billing period. */
      active_devices: Schema.Int.check(Schema.isGreaterThan(0)),
    }),
    render: ({ active_devices }, { tenantName, host }) => ({
      subject: "Your Mattrax Cloud tenant has more than 5 active devices",
      preview: `${active_devices} active devices this billing period.`,
      heading: "More than 5 active devices",
      intro: [
        `${tenantName} at ${host} has ${active_devices} active devices this billing period.`,
        "The first 5 active devices on a Mattrax Cloud tenant are free. Each additional device costs $3 per month.",
      ],
      body: ["Add billing in Mattrax Cloud to cover devices beyond the free tier. Devices are never blocked from enrolling."],
    }),
  }),
  apns_certificate_expiring: define({
    params: Schema.Struct({
      /** Unix seconds. */
      expires_at: Schema.Int,
    }),
    render: ({ expires_at }, { tenantName, host, hosted }) => ({
      subject: hosted
        ? "Your Apple push certificate expires soon"
        : "Apple push certificate expiring on a self-hosted Mattrax server",
      preview: `It expires on ${isoDate(expires_at)}.`,
      heading: "Your Apple push certificate expires soon",
      intro: [
        `The Apple push (APNs) certificate for ${tenantName} expires on ${isoDate(expires_at)}.`,
        "Apple devices stop receiving management commands once it expires.",
      ],
      body: [`Renew it from the same Apple ID that created it, using your Mattrax server at ${host}.`],
    }),
  }),
} as const;

export type TemplateId = keyof typeof TEMPLATES;

export const isTemplateId = (id: string): id is TemplateId => Object.hasOwn(TEMPLATES, id);

/** Who a tenant's mail claims to be from, above and below the template. */
function framing({ tenantName, hosted }: TemplateContext, host: string): Pick<EmailContent, "notice" | "footer"> & { from: Sender } {
  if (hosted) {
    return { from: MATTRAX_SENDER, footer: [`Sent by Mattrax Cloud for ${tenantName}.`] };
  }
  return {
    from: SELF_HOSTED_SENDER,
    notice: {
      title: "From a self-hosted Mattrax server",
      body: `${tenantName} runs its own Mattrax server at ${host}. Mattrax delivers this email for it but does not run the server.`,
    },
    footer: [
      `Sent through Mattrax Services for the self-hosted server at ${host}.`,
      `Not expecting this? Ignore it, or report abuse to ${OPERATOR_EMAIL}.`,
    ],
  };
}

/** Validate a template's params and render it, or null when the params do not match its schema. */
export function renderTemplate(id: TemplateId, params: unknown, context: TemplateContext) {
  const template = TEMPLATES[id] as Template<unknown>;
  const decoded = Schema.decodeUnknownOption(template.params)(params);
  if (Option.isNone(decoded)) return null;
  const host = hostOf(context.serverOrigin);
  const { from, ...frame } = framing(context, host);
  return { from, ...renderEmail({ ...template.render(decoded.value, { ...context, host }), ...frame }) };
}