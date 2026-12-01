import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { ApnsIdentityError, makeApnsIdentityClient } from "./apnsIdentity.ts";

const status = {
  available: true,
  state: "approved",
  message: "Approved",
  approval: null,
};

describe("services APNs identity client", () => {
  it("authenticates and sends only the public CSR", async () => {
    const captured: Array<{ url: string; authorization: string | null; body: unknown }> = [];
    const client = makeApnsIdentityClient({
      url: "https://services.test",
      licenseKey: "mtx_lic_test",
      fetch: async (input, init) => {
        const request = new Request(input, init);
        const text = await request.text();

        captured.push({
          url: request.url,
          authorization: request.headers.get("authorization"),
          body: text ? JSON.parse(text) : undefined,
        });

        return Response.json(
          request.url.endsWith("/status")
            ? status
            : {
                requestId: "apns_0123456789abcdef0123456789abcdef",
                plist: "cGxpc3Q=",
                certificateSigningRequest: "Y3Ny",
                signature: "c2ln",
                certificateChain: "Y2hhaW4=",
                issuedAt: "2026-12-01T00:00:00.000Z",
              },
        );
      },
    });

    await Effect.runPromise(client.status({ origin: "https://deploy.test" }));
    const issued = await Effect.runPromise(
      client.requestCsr({
        origin: "https://deploy.test",
        csrDer: "Y3Ny",
        organization: "Acme",
        organizationalUnit: "tenant-1",
      }),
    );

    expect(captured[0]).toMatchObject({
      url: "https://services.test/v1/apns/identity/status",
      authorization: "Bearer mtx_lic_test",
      body: { origin: "https://deploy.test" },
    });
    expect(captured[1]?.url).toBe("https://services.test/v1/apns/identity/csr");
    expect(captured[1]?.body).toMatchObject({ csr: "Y3Ny" });
    expect(JSON.stringify(captured[1]?.body)).not.toContain("private");
    expect(issued.requestId).toMatch(/^apns_/);
  });

  it("surfaces the state from a pending approval response", async () => {
    const client = makeApnsIdentityClient({
      url: "https://services.test",
      licenseKey: "mtx_lic_test",
      fetch: async () =>
        Response.json(
          { message: "Awaiting approval", state: "pending_approval" },
          { status: 409 },
        ),
    });

    const error = await Effect.runPromise(
      Effect.flip(
        client.requestCsr({
          origin: "https://deploy.test",
          csrDer: "Y3Ny",
          organization: "Acme",
          organizationalUnit: "tenant-1",
        }),
      ),
    );

    expect(error).toBeInstanceOf(ApnsIdentityError);
    expect(error).toMatchObject({ status: 409, state: "pending_approval" });
  });
});
