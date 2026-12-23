import { Effect, Layer } from "effect";
import { HttpServerRequest } from "effect/http";
import { array, asyncProperty, assert, constant, integer, oneof, record } from "fast-check";
import { describe, it } from "vite-plus/test";
import { completeLink, createApproval, heartbeat, revokeLink, unlinkMe } from "./links";
import { migratedDatabase, testServices } from "./test-d1";
import { HEADER_KEY_ID, HEADER_REQUEST_ID, HEADER_TIMESTAMP, authorizationHeader, canonicalRequest, sha256HexBytes } from "./signing";

const ORIGIN = "https://pki.example.com";
const TENANTS = ["contoso", "fabrikam"] as const;
const ORG = "org_contoso";
const USER = "user_owner";
const user = { id: USER, name: "Owner", email: "owner@example.com" };

type Db = ReturnType<typeof migratedDatabase>;

interface ServerKey {
  readonly pair: CryptoKeyPair;
  readonly publicKey: Uint8Array;
  readonly sha256: string;
}

let keysPromise: Promise<ServerKey[]> | undefined;
const serverKeys = () => {
  keysPromise ??= Promise.all(
    [0, 1, 2].map(async () => {
      const pair = (await crypto.subtle.generateKey({ name: "ML-DSA-65" }, true, ["sign", "verify"])) as CryptoKeyPair;
      const publicKey = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", pair.publicKey));
      return { pair, publicKey, sha256: await sha256HexBytes(publicKey) };
    }),
  );
  return keysPromise;
};

const seeded = () => {
  const db = migratedDatabase();
  db.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?1, 'Owner', 'owner@example.com', 1, 0, 0)").run(USER);
  db.prepare("INSERT INTO organization (id, name, slug, createdAt) VALUES (?1, 'Contoso', 'contoso', 0)").run(ORG);
  db.prepare("INSERT INTO member (id, organizationId, userId, role, createdAt) VALUES ('mem_1', ?1, ?2, 'owner', 0)").run(ORG, USER);
  db.prepare(
    "INSERT INTO subscription (id, plan, referenceId, stripeCustomerId, stripeSubscriptionId, status) VALUES ('sub_1', 'services-self-hosted', ?1, 'cus_1', NULL, 'active')",
  ).run(ORG);
  return db;
};

type Outcome<A> = { readonly ok: true; readonly value: A } | { readonly ok: false; readonly tag: string; readonly code: string };

const run = <A, E extends { readonly _tag: string }, R>(db: Db, effect: Effect.Effect<A, E, R>, request?: Request): Promise<Outcome<A>> => {
  const services = testServices(db);
  const layer = request
    ? Layer.merge(services, Layer.succeed(HttpServerRequest.HttpServerRequest, HttpServerRequest.fromWeb(request)))
    : services;
  const matched = effect.pipe(
    Effect.match({
      onFailure: (error): Outcome<A> => ({ ok: false, tag: error._tag, code: "code" in error && typeof error.code === "string" ? error.code : "" }),
      onSuccess: (value): Outcome<A> => ({ ok: true, value }),
    }),
    Effect.provide(layer),
  );
  return Effect.runPromise(matched as Effect.Effect<Outcome<A>, never, never>);
};

let requests = 0;
const signed = async (method: "POST" | "DELETE", path: string, body: string, keyId: string, privateKey: CryptoKey) => {
  requests += 1;
  const timestamp = String(Math.floor(Date.now() / 1000));
  const requestId = `req_model_${requests}`;
  const bytes = new TextEncoder().encode(body);
  const bodySha256 = await sha256HexBytes(bytes);
  const canonical = canonicalRequest({ method, target: path, timestamp, requestId, bodySha256, keyId });
  const signature = new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, privateKey, new TextEncoder().encode(canonical)));
  const headers: Record<string, string> = {
    [HEADER_KEY_ID]: keyId,
    [HEADER_REQUEST_ID]: requestId,
    [HEADER_TIMESTAMP]: timestamp,
    authorization: authorizationHeader(signature),
  };
  if (method === "POST") headers["content-type"] = "application/json";
  return new Request(`https://mattrax.app${path}`, method === "POST" ? { method, headers, body } : { method, headers });
};

type Command =
  | { readonly kind: "approve"; readonly tenant: number; readonly key: number }
  | { readonly kind: "complete"; readonly approval: number; readonly key: number }
  | { readonly kind: "heartbeat"; readonly link: number }
  | { readonly kind: "unlink"; readonly link: number }
  | { readonly kind: "revoke"; readonly link: number };

const command = oneof(
  record({ kind: constant("approve" as const), tenant: integer({ min: 0, max: TENANTS.length - 1 }), key: integer({ min: 0, max: 2 }) }),
  record({ kind: constant("complete" as const), approval: integer({ min: 0, max: 5 }), key: integer({ min: 0, max: 2 }) }),
  record({ kind: constant("complete" as const), approval: integer({ min: 0, max: 5 }), key: integer({ min: 0, max: 2 }) }),
  record({ kind: constant("heartbeat" as const), link: integer({ min: 0, max: 3 }) }),
  record({ kind: constant("unlink" as const), link: integer({ min: 0, max: 3 }) }),
  record({ kind: constant("revoke" as const), link: integer({ min: 0, max: 3 }) }),
);

interface ApprovalModel {
  readonly code: string;
  readonly tenant: string;
  readonly key: number;
  linkId?: string;
}

interface LinkModel {
  readonly id: string;
  readonly key: number;
  status: "active" | "revoked";
}

class Mismatch extends Error {}

const check = (condition: boolean, message: string) => {
  if (!condition) throw new Mismatch(message);
};

/** Runs one generated sequence against the real link flow and a model of it. */
const runSequence = async (commands: readonly Command[]) => {
  const keys = await serverKeys();
  const db = seeded();
  const approvals: ApprovalModel[] = [];
  const links: LinkModel[] = [];
  const linkedKeys = new Map<number, string>();
  for (const step of commands) {
    switch (step.kind) {
      case "approve": {
        const tenant = TENANTS[step.tenant] ?? TENANTS[0];
        const outcome = await run(
          db,
          createApproval(
            user,
            {
              organization_id: ORG,
              origin: ORIGIN,
              tenant_id: tenant,
              name: "Contoso",
              key_sha256: keys[step.key]?.sha256 ?? "",
              requested_by: "admin@contoso.example",
              state: "opaque-state",
            },
            () => Effect.succeed("https://checkout.stripe.test/session"),
          ),
        );
        check(outcome.ok && "redirect" in outcome.value, `a subscribed approval returned ${JSON.stringify(outcome)}`);
        if (outcome.ok && "redirect" in outcome.value) {
          const code = new URL(outcome.value.redirect).searchParams.get("code") ?? "";
          approvals.push({ code, tenant, key: step.key });
        }
        break;
      }
      case "complete": {
        const approval = approvals[step.approval];
        const key = keys[step.key];
        if (!approval || !key) break;
        const body = JSON.stringify({ code: approval.code, public_key: Buffer.from(key.publicKey).toString("base64"), origin: ORIGIN, tenant_id: approval.tenant });
        const request = await signed("POST", "/services/api/v1/tenant-links/complete", body, `sha256:${key.sha256}`, key.pair.privateKey);
        const outcome = await run(db, completeLink(JSON.parse(body)), request);
        if (step.key !== approval.key) {
          check(!outcome.ok && outcome.tag === "Forbidden", `completing with another key than approved returned ${JSON.stringify(outcome)}`);
        } else if (approval.linkId) {
          check(outcome.ok && outcome.value.link_id === approval.linkId, `retrying a completion returned ${JSON.stringify(outcome)}, not ${approval.linkId}`);
        } else if (linkedKeys.has(step.key)) {
          check(!outcome.ok && outcome.code === "link_key_in_use", `a second link for one key returned ${JSON.stringify(outcome)}`);
        } else {
          check(outcome.ok, `a fresh completion failed: ${JSON.stringify(outcome)}`);
          if (outcome.ok) {
            approval.linkId = outcome.value.link_id;
            linkedKeys.set(step.key, outcome.value.link_id);
            links.push({ id: outcome.value.link_id, key: step.key, status: "active" });
          }
        }
        break;
      }
      case "heartbeat": {
        const link = links[step.link];
        const key = link ? keys[link.key] : undefined;
        if (!link || !key) break;
        const body = JSON.stringify({ origin: ORIGIN, version: "1.0.0", active_devices: 1, apns_expires_at: null, warnings: [] });
        const request = await signed("POST", "/services/api/v1/tenant-links/me/heartbeat", body, link.id, key.pair.privateKey);
        const outcome = await run(db, heartbeat(JSON.parse(body)), request);
        if (link.status === "active") {
          check(outcome.ok && outcome.value.billing_status === "active", `an active link's heartbeat returned ${JSON.stringify(outcome)}`);
        } else {
          check(!outcome.ok && outcome.code === "link_revoked", `a revoked link's heartbeat returned ${JSON.stringify(outcome)}`);
        }
        break;
      }
      case "unlink": {
        const link = links[step.link];
        const key = link ? keys[link.key] : undefined;
        if (!link || !key) break;
        const request = await signed("DELETE", "/services/api/v1/tenant-links/me", "", link.id, key.pair.privateKey);
        const outcome = await run(db, unlinkMe(), request);
        if (link.status === "active") {
          check(outcome.ok, `unlinking an active link failed: ${JSON.stringify(outcome)}`);
        } else {
          check(!outcome.ok, "a revoked link unlinked itself again");
        }
        link.status = "revoked";
        break;
      }
      case "revoke": {
        const link = links[step.link];
        if (!link) break;
        const outcome = await run(db, revokeLink(user, link.id));
        check(outcome.ok, `the owner couldn't revoke ${link.id}: ${JSON.stringify(outcome)}`);
        link.status = "revoked";
        break;
      }
    }
    const rows = db.prepare("SELECT id, status FROM tenant_links ORDER BY id").all() as { id: string; status: string }[];
    const stored = Object.fromEntries(rows.map((row) => [row.id, row.status]));
    const expected = Object.fromEntries(links.map((link) => [link.id, link.status]));
    check(JSON.stringify(stored) === JSON.stringify(Object.fromEntries(Object.entries(expected).sort(([left], [right]) => left.localeCompare(right)))), `stored links ${JSON.stringify(stored)}, the model has ${JSON.stringify(expected)}`);
    const completed = db.prepare("SELECT COUNT(*) AS count FROM link_approvals WHERE link_id IS NOT NULL").get() as { count: number } | undefined;
    check((completed?.count ?? 0) === approvals.filter((approval) => approval.linkId).length, "an approval yielded more than one link");
  }
};

describe("link lifecycle model", () => {
  it("keeps links, completions and revocations consistent under any sequence of calls", async () => {
    await assert(
      asyncProperty(array(command, { minLength: 1, maxLength: 14 }), async (commands) => {
        await runSequence(commands);
      }),
      { numRuns: 40 },
    );
  }, 120_000);
});