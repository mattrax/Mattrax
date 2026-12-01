import { Effect, Layer } from "effect";
import { HttpServerResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import {
  ScimOperations,
  makeScimOperations,
  scimHandler,
  scimRoutes,
} from "@mattrax/enterprise-api";
import { makeDb, makeHttpHandler, runEffect } from "./helpers.js";

const tenantId = "tenant-acme";
const token = "directory-token";

const sha256Hex = async (value: string) => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));

  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
};

const makeScimDb = async () => {
  const db = makeDb();
  const at = new Date(0);

  db.store.scim_token.push({
    id: "scim-token",
    organizationId: tenantId,
    name: "IdP connector",
    tokenHash: await sha256Hex(token),
    lastUsedAt: null,
    expiresAt: null,
    revokedAt: null,
    createdAt: at,
    updatedAt: at,
  });

  return db;
};

const makeRouter = (db: ReturnType<typeof makeDb>) =>
  makeHttpHandler(scimRoutes.pipe(Layer.provideMerge(Layer.succeed(Db, db))));

const call = (handler: ReturnType<typeof makeRouter>, path: string, init: RequestInit = {}) =>
  handler(
    new Request(`https://enterprise.test/scim/v2/${tenantId}${path}`, {
      ...init,
      headers: {
        authorization: `Bearer ${token}`,
        ...(init.body === undefined ? {} : { "content-type": "application/json" }),
        ...init.headers,
      },
    }),
  );

const createUser = async (
  handler: ReturnType<typeof makeRouter>,
  body: unknown = { userName: "ada@example.com" },
) => {
  const response = await call(handler, "/Users", { method: "POST", body: JSON.stringify(body) });

  expect(response.status).toBe(201);

  return (await response.json()) as { id: string };
};

describe("SCIM HTTP codec and router", () => {
  it("serves the service provider configuration", async () => {
    const handler = makeRouter(await makeScimDb());
    const response = await call(handler, "");

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toMatchObject({
      schemas: ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
      patch: { supported: true },
      filter: { supported: false, maxResults: 200 },
    });
  });

  it("creates, lists, reads and updates a user", async () => {
    const handler = makeRouter(await makeScimDb());
    const created = await createUser(handler, {
      userName: "Ada@Example.com",
      externalId: "idp-1",
      name: { givenName: "Ada", familyName: "Lovelace" },
    });

    expect(created).toMatchObject({
      schemas: ["urn:ietf:params:scim:schemas:core:2.0:User"],
      userName: "ada@example.com",
      externalId: "idp-1",
      name: { formatted: "Ada Lovelace", givenName: "Ada Lovelace" },
      emails: [{ value: "ada@example.com", primary: true }],
      active: true,
    });

    const retried = await call(handler, "/Users", {
      method: "POST",
      body: JSON.stringify({ userName: "ada@example.com", name: { formatted: "Ada L" } }),
    });
    expect(retried.status).toBe(200);
    expect((await retried.json()) as { id: string }).toMatchObject({
      id: created.id,
      name: { formatted: "Ada L" },
    });

    const listed = await call(handler, "/Users");
    expect(listed.status).toBe(200);
    await expect(listed.json()).resolves.toMatchObject({
      schemas: ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
      totalResults: 1,
      Resources: [{ id: created.id, userName: "ada@example.com" }],
    });

    const patched = await call(handler, `/Users/${created.id}`, {
      method: "PATCH",
      body: JSON.stringify({
        Operations: [
          { op: "replace", path: "name.formatted", value: "Changed" },
          { op: "replace", path: "active", value: false },
        ],
      }),
    });
    expect(patched.status).toBe(200);
    await expect(patched.json()).resolves.toMatchObject({
      id: created.id,
      name: { formatted: "Changed" },
      active: false,
    });

    const deleted = await call(handler, `/Users/${created.id}`, { method: "DELETE" });
    expect(deleted.status).toBe(204);

    const missing = await call(handler, `/Users/${created.id}`);
    expect(missing.status).toBe(404);
    await expect(missing.json()).resolves.toMatchObject({
      schemas: ["urn:ietf:params:scim:api:messages:2.0:Error"],
      status: "404",
      detail: "User not found",
    });
  });

  it("maps user codec and domain failures to SCIM errors", async () => {
    const handler = makeRouter(await makeScimDb());

    const malformed = await call(handler, "/Users", { method: "POST", body: "{" });
    expect(malformed.status).toBe(400);
    await expect(malformed.json()).resolves.toMatchObject({
      status: "400",
      scimType: "invalidSyntax",
      detail: "Request body must be valid JSON",
    });

    const invalidPayload = await call(handler, "/Users", {
      method: "POST",
      body: JSON.stringify({ userName: 5 }),
    });
    expect(invalidPayload.status).toBe(400);
    await expect(invalidPayload.json()).resolves.toMatchObject({
      status: "400",
      scimType: "invalidValue",
      detail: "Invalid SCIM user payload",
    });

    const invalidEmail = await call(handler, "/Users", {
      method: "POST",
      body: JSON.stringify({ userName: "ada" }),
    });
    expect(invalidEmail.status).toBe(400);
    await expect(invalidEmail.json()).resolves.toMatchObject({
      status: "400",
      detail: "userName must be an email address",
    });

    const first = await createUser(handler, { userName: "one@example.com" });
    const second = await createUser(handler, { userName: "two@example.com" });

    const conflict = await call(handler, `/Users/${first.id}`, {
      method: "PATCH",
      body: JSON.stringify({
        Operations: [{ op: "replace", path: "userName", value: "two@example.com" }],
      }),
    });
    expect(conflict.status).toBe(409);
    await expect(conflict.json()).resolves.toMatchObject({
      status: "409",
      scimType: "uniqueness",
      detail: "userName is already in use",
    });
    expect(second.id).not.toBe(first.id);
  });

  it("creates, lists, patches and deletes a group", async () => {
    const handler = makeRouter(await makeScimDb());
    const first = await createUser(handler, { userName: "ada@example.com" });
    const second = await createUser(handler, { userName: "bob@example.com" });

    const created = await call(handler, "/Groups", {
      method: "POST",
      body: JSON.stringify({ displayName: "Staff", members: [{ value: first.id }] }),
    });
    expect(created.status).toBe(201);
    const group = (await created.json()) as {
      id: string;
      members: Array<{ value: string; display: string }>;
    };
    expect(group).toMatchObject({
      schemas: ["urn:ietf:params:scim:schemas:core:2.0:Group"],
      displayName: "Staff",
      members: [{ value: first.id, display: "ada@example.com", type: "User" }],
    });

    const listed = await call(handler, "/Groups");
    await expect(listed.json()).resolves.toMatchObject({
      totalResults: 1,
      Resources: [{ id: group.id, displayName: "Staff" }],
    });

    const partiallyInvalid = await call(handler, `/Groups/${group.id}`, {
      method: "PATCH",
      body: JSON.stringify({
        Operations: [
          { op: "add", path: "members", value: [{ value: second.id }] },
          { op: "invalid", path: "members", value: [] },
        ],
      }),
    });
    expect(partiallyInvalid.status).toBe(400);
    await expect(partiallyInvalid.json()).resolves.toMatchObject({
      status: "400",
      scimType: "invalidValue",
    });

    const unchanged = await call(handler, `/Groups/${group.id}`);
    await expect(unchanged.json()).resolves.toMatchObject({
      members: [{ value: first.id }],
    });

    const replaced = await call(handler, `/Groups/${group.id}`, {
      method: "PATCH",
      body: JSON.stringify({
        Operations: [{ op: "replace", path: "members", value: [{ value: second.id }] }],
      }),
    });
    expect(replaced.status).toBe(200);
    await expect(replaced.json()).resolves.toMatchObject({
      members: [{ value: second.id, display: "bob@example.com" }],
    });

    const noPath = await call(handler, `/Groups/${group.id}`, {
      method: "PATCH",
      body: JSON.stringify({ Operations: [{ op: "replace", value: [] }] }),
    });
    expect(noPath.status).toBe(200);
    await expect(noPath.json()).resolves.toMatchObject({ members: [] });

    const malformedMembers = await call(handler, `/Groups/${group.id}`, {
      method: "PATCH",
      body: JSON.stringify({
        Operations: [{ op: "add", path: "members", value: "not-an-array" }],
      }),
    });
    expect(malformedMembers.status).toBe(400);
    await expect(malformedMembers.json()).resolves.toMatchObject({
      status: "400",
      scimType: "invalidValue",
      detail: "A members operation needs an array value",
    });

    const deleted = await call(handler, `/Groups/${group.id}`, { method: "DELETE" });
    expect(deleted.status).toBe(204);

    const missing = await call(handler, `/Groups/${group.id}`);
    expect(missing.status).toBe(404);
    await expect(missing.json()).resolves.toMatchObject({
      status: "404",
      detail: "Group not found",
    });
  });

  it("renders a database failure as a generic SCIM error", async () => {
    const db = await makeScimDb();
    const handler = makeRouter(db);
    db.failNextWrite("insert", "user");

    const response = await call(handler, "/Users", {
      method: "POST",
      body: JSON.stringify({ userName: "ada@example.com" }),
    });

    expect(response.status).toBe(500);
    await expect(response.json()).resolves.toMatchObject({
      schemas: ["urn:ietf:params:scim:api:messages:2.0:Error"],
      status: "500",
      detail: "SCIM request failed",
    });
    expect(db.store.user).toEqual([]);
  });

  it("keeps handler-level method and path errors", async () => {
    const db = await makeScimDb();
    const request = (method: string, path: string) =>
      ({
        headers: { authorization: `Bearer ${token}` },
        url: `https://enterprise.test/scim/v2/${tenantId}${path}`,
        method,
        json: Effect.succeed({}),
      }) as any;

    const method = await runEffect(
      scimHandler(request("PUT", "/Users")).pipe(
        Effect.provideService(Db, db),
        Effect.provideService(ScimOperations, makeScimOperations(db)),
      ),
    );
    expect(method.status).toBe(405);
    await expect(HttpServerResponse.toWeb(method).json()).resolves.toMatchObject({
      status: "405",
      detail: "Method not allowed",
    });

    const unknown = await runEffect(
      scimHandler(request("GET", "/Unknown")).pipe(
        Effect.provideService(Db, db),
        Effect.provideService(ScimOperations, makeScimOperations(db)),
      ),
    );
    expect(unknown.status).toBe(404);
    await expect(HttpServerResponse.toWeb(unknown).json()).resolves.toMatchObject({
      status: "404",
      detail: "Unknown SCIM endpoint",
    });
  });

  it("pages a SCIM list response with startIndex and count", async () => {
    const handler = makeRouter(await makeScimDb());

    for (const name of ["a", "b", "c"])
      await createUser(handler, { userName: `${name}@example.com` });

    const response = await call(handler, "/Users?startIndex=2&count=1");

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toMatchObject({
      schemas: ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
      totalResults: 3,
      startIndex: 2,
      itemsPerPage: 1,
      Resources: [{ userName: "b@example.com" }],
    });

    // count=0 reads the total without materialising resources.
    const empty = await call(handler, "/Users?count=0");

    await expect(empty.json()).resolves.toMatchObject({
      totalResults: 3,
      startIndex: 1,
      itemsPerPage: 0,
      Resources: [],
    });

    // An invalid value falls back to the default page instead of erroring.
    const fallback = await call(handler, "/Users?startIndex=not-a-number&count=-4");

    await expect(fallback.json()).resolves.toMatchObject({ totalResults: 3, startIndex: 1 });
  });

  it("throttles the token last-used marker", async () => {
    const db = await makeScimDb();
    const handler = makeRouter(db);

    await call(handler, "");
    const first = db.store.scim_token[0].lastUsedAt;
    expect(first).toBeInstanceOf(Date);

    // A second call within the interval does not write the marker again.
    await call(handler, "");
    expect(db.store.scim_token[0].lastUsedAt).toBe(first);

    // Once the marker is stale it is refreshed.
    const stale = new Date(Date.now() - 10 * 60 * 1000);
    db.store.scim_token[0].lastUsedAt = stale;
    await call(handler, "");

    expect(db.store.scim_token[0].lastUsedAt.getTime()).toBeGreaterThan(stale.getTime());
  });
});
