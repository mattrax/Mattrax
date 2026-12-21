/**
 * Tenant email templates. Templates live in code; Services stores only the
 * template ID and redacted metadata. A breaking change to a template's
 * params needs a new template ID.
 *
 * The tenant name only ever appears in the body: tenants choose their own
 * names, and a name in the subject or sender would let someone send
 * "PayPal Security" mail from our domain.
 */
import { Option, Schema } from "effect";

export interface TemplateContext {
  readonly tenantName: string;
  readonly serverOrigin: string;
}

interface Template<P> {
  readonly params: Schema.Decoder<P>;
  readonly render: (params: P, context: TemplateContext) => { readonly subject: string; readonly text: string };
}

const define = <P>(template: Template<P>) => template;

const isoDate = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 10);

export const TEMPLATES = {
  login_code: define({
    params: Schema.Struct({
      /** The code the person types into their Mattrax server. */
      code: Schema.String.check(Schema.isPattern(/^[A-Za-z0-9-]{4,16}$/)),
    }),
    render: ({ code }, { tenantName, serverOrigin }) => ({
      subject: "Your Mattrax sign-in code",
      text: [
        `Your sign-in code for ${tenantName} is ${code}`,
        "",
        `It is for ${serverOrigin} and expires soon. If you did not ask for it, you can ignore this email.`,
        "",
      ].join("\n"),
    }),
  }),
  apns_certificate_expiring: define({
    params: Schema.Struct({
      /** Unix seconds. */
      expires_at: Schema.Int,
    }),
    render: ({ expires_at }, { tenantName, serverOrigin }) => ({
      subject: "Your Apple push certificate expires soon",
      text: [
        `The Apple push (APNs) certificate for ${tenantName} expires on ${isoDate(expires_at)}.`,
        "",
        "Apple devices stop receiving management commands once it expires. Renew it from the same Apple ID that created it,",
        `using your Mattrax server at ${serverOrigin}.`,
        "",
      ].join("\n"),
    }),
  }),
} as const;

export type TemplateId = keyof typeof TEMPLATES;

export const isTemplateId = (id: string): id is TemplateId => Object.hasOwn(TEMPLATES, id);

/** Validate a template's params and render it, or null when the params do not match its schema. */
export function renderTemplate(id: TemplateId, params: unknown, context: TemplateContext) {
  const template = TEMPLATES[id] as Template<unknown>;
  const decoded = Schema.decodeUnknownOption(template.params)(params);
  return Option.isSome(decoded) ? template.render(decoded.value, context) : null;
}