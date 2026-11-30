import { Layer } from "effect";
import { webhookUrlProblem } from "@mattrax/enterprise-domain";
import { WebhookUrlPolicy } from "./webhooks.js";
import type { WebhookUrlPolicyService } from "./webhooks.js";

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
