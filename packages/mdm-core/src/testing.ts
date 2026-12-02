import { Effect, Layer } from "effect";
import { webhookUrlProblem } from "@mattrax/enterprise-domain";
import { WebhookUrlPolicy } from "./webhooks.js";
import type { WebhookUrlPolicyService } from "./webhooks.js";
import { WebhookDestinationPolicy } from "./webhookDestination.js";
import type { WebhookDestinationPolicyService } from "./webhookDestination.js";

const loopbackHost = (hostname: string): boolean =>
  hostname === "localhost" || hostname.startsWith("127.") || hostname === "::1" || hostname === "[::1]";

/**
 * Test-only connection policy: it permits a loopback mock server and otherwise
 * applies the production SSRF guard. This lives on `@mattrax/mdm-core/testing`
 * so a host cannot import it from the production entry point by accident.
 */
export const webhookUrlPolicyTest: WebhookUrlPolicyService = {
  problem: (input) => {
    let url: URL;

    try {
      url = new URL(input.trim());
    } catch {
      return webhookUrlProblem(input);
    }

    if (url.protocol === "https:" && loopbackHost(url.hostname.toLowerCase().replace(/\.$/, "")))
      return null;

    return webhookUrlProblem(input);
  },
};

export const WebhookUrlPolicyTest = Layer.succeed(WebhookUrlPolicy, webhookUrlPolicyTest);

/**
 * Test-only resolved-address policy. A suite that has already replaced the
 * transport with a fake should not also resolve real DNS, so this permits every
 * URL the syntax policy accepted. Tests that exercise the resolver build a
 * policy with `makeWebhookDestinationPolicy` and a fake lookup instead.
 */
export const webhookDestinationPolicyTest: WebhookDestinationPolicyService = {
  check: () => Effect.succeed({ ok: true } as const),
};

export const WebhookDestinationPolicyTest = Layer.succeed(
  WebhookDestinationPolicy,
  webhookDestinationPolicyTest,
);
