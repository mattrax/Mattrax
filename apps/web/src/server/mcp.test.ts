import { Effect, Logger } from "effect";
import { HttpClient, HttpClientError, HttpClientRequest, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import { ApiClient } from "./api-client";
import { isMcpCredentialRouteAllowed } from "@mattrax/enterprise-domain";
import { fetchMcpApi, handleMcpRequestEffect, shouldExposeMcpPath } from "./mcp.ts";

describe("MCP path exposure", () => {
  it("never exposes device handover, including the token download", () => {
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/handover")).toBe(false);
    expect(
      shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/handover/:archiveId/download"),
    ).toBe(false);
    // The impact read shares the prefix, so it is blocked by the same rule.
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/handover-impact")).toBe(false);
  });

  it("never exposes approval administration or decision endpoints", () => {
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/approvals")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/approvals/:approvalId/approve")).toBe(
      false,
    );
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/approval-policies")).toBe(false);
  });

  it("never exposes per-device secret reads", () => {
    for (const path of [
      "/api/v1/tenants/:tenantId/devices/:id/recovery-key",
      "/api/v1/tenants/:tenantId/devices/:id/local-admin",
      "/api/v1/tenants/:tenantId/devices/:id/activation-lock-bypass-code",
    ]) {
      expect(shouldExposeMcpPath(path)).toBe(false);
      // Whole-segment matching, so a trailing slash or extra segment is denied too.
      expect(shouldExposeMcpPath(`${path}/`)).toBe(false);
      expect(shouldExposeMcpPath(`${path}/extra`)).toBe(false);
    }
  });

  it("never exposes account-recovery approval", () => {
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/recovery/approve")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/recovery/approve/")).toBe(false);
  });

  it("allows the gateway's own bootstrap but not the hidden routes", () => {
    // The gateway calls this with the delegated bearer before it builds tools.
    expect(isMcpCredentialRouteAllowed("/api/v1/mcp/context")).toBe(true);
    expect(isMcpCredentialRouteAllowed("/API/V1/MCP/CONTEXT/")).toBe(true);

    // The REST API enforces the same list the tool catalogue hides.
    expect(isMcpCredentialRouteAllowed("/api/v1/tenants/:tenantId/webhooks")).toBe(false);
    expect(isMcpCredentialRouteAllowed("/api/v1/tenants/:tenantId/backups")).toBe(false);
    expect(isMcpCredentialRouteAllowed("/api/v1/tenants/:tenantId/devices")).toBe(true);
  });

  it("still exposes ordinary device reads and commands", () => {
    expect(shouldExposeMcpPath("/api/v1/me")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/me/deletion")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id/action")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id/applications")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id/effective-policy")).toBe(
      true,
    );
  });
});

describe("MCP request logging", () => {
  it("logs a failed context lookup without the request headers", async () => {
    const messages: Array<unknown> = [];
    const logger = Logger.make((options) => messages.push(options.message));

    const response = await Effect.runPromise(
      Effect.scoped(
        handleMcpRequestEffect(
          new Request("https://app.test/mcp", {
            method: "POST",
            headers: { authorization: "Bearer secret-token" },
          }),
        ),
      ).pipe(
        Effect.provide(
          ApiClient.fromClient(
            HttpClient.make((request) =>
              Effect.fail(
                new HttpClientError.HttpClientError({
                  reason: new HttpClientError.TransportError({
                    request,
                    cause: new Error("api down"),
                  }),
                }),
              ),
            ),
          ),
        ),
        Effect.provide(Logger.layer([logger])),
      ),
    );

    expect(response.status).toBe(503);
    expect(messages).toHaveLength(1);

    const [message, annotations] = messages[0] as [string, { error: string }];
    expect(message).toBe("MCP context lookup failed");
    expect(annotations.error).toEqual(expect.any(String));
    expect(JSON.stringify(messages)).not.toContain("secret-token");
  });
});

const layerFor = (response: Response) =>
  ApiClient.fromClient(
    HttpClient.make((request) => Effect.succeed(HttpClientResponse.fromWeb(request, response))),
  );

describe("MCP response lifecycle", () => {
  it("fails malformed JSON instead of returning a successful null", async () => {
    const program = fetchMcpApi("Bearer token", "/api/openapi.json").pipe(
      Effect.provide(
        layerFor(new Response("not json", { headers: { "content-type": "application/json" } })),
      ),
    );

    await expect(Effect.runPromise(program)).rejects.toThrow(/malformed JSON/);
  });

  it("decodes non-2xx JSON so tool failures stay model-visible", async () => {
    const program = fetchMcpApi("Bearer token", "/api/openapi.json").pipe(
      Effect.provide(layerFor(Response.json({ message: "denied" }, { status: 403 }))),
    );

    await expect(Effect.runPromise(program)).resolves.toMatchObject({
      status: 403,
      ok: false,
      data: { message: "denied" },
    });
  });

  it("rejects oversized binary bodies before base64 buffering", async () => {
    const program = fetchMcpApi("Bearer token", "/api/binary").pipe(
      Effect.provide(
        layerFor(
          new Response(new Uint8Array(4 * 1024 * 1024 + 1), {
            headers: { "content-type": "application/octet-stream" },
          }),
        ),
      ),
    );

    await expect(Effect.runPromise(program)).rejects.toBeDefined();
  });

  it("marks real API dispatches so the backend can derive their audit entry", async () => {
    let seen: HttpClientRequest.HttpClientRequest | undefined;
    const layer = ApiClient.fromClient(
      HttpClient.make((request) => {
        seen = request;

        return Effect.succeed(HttpClientResponse.fromWeb(request, Response.json({ ok: true })));
      }),
    );

    await Effect.runPromise(
      fetchMcpApi("Bearer token", "/api/v1/tenants/tenant-1/devices").pipe(Effect.provide(layer)),
    );

    expect(seen?.headers["x-mattrax-mcp-authorization"]).toBe("Bearer token");
    expect(seen?.url).toBe("https://api.mattrax.internal/api/v1/tenants/tenant-1/devices");
  });
});
