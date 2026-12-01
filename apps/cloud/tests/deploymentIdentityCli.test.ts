import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
  deploymentIdFromFingerprint,
  deploymentKeyFingerprint,
  exportDeploymentPublicKey,
  generateDeploymentKeyPair,
} from "@mattrax/crypto";
import { registerDeploymentIdentityForRotation } from "../scripts/deploymentIdentityCli.ts";

describe("deployment identity CLI registration", () => {
  it("registers through the supplied fetch instead of requiring an Effect HttpClient", async () => {
    const pair = await generateDeploymentKeyPair();
    const publicKey = await exportDeploymentPublicKey(pair.publicKey);
    const fingerprint = await deploymentKeyFingerprint(publicKey);
    const captured: Array<{ url: string; authorization: string | null; body: unknown }> = [];

    await Effect.runPromise(
      registerDeploymentIdentityForRotation({
        servicesUrl: "https://services.test/",
        licenseKey: "mtx_lic_cli_test",
        fetch: async (input, init) => {
          const request = new Request(input, init);
          const text = await request.text();

          captured.push({
            url: request.url,
            authorization: request.headers.get("authorization"),
            body: text ? JSON.parse(text) : undefined,
          });

          return Response.json({
            status: "ok",
            fingerprint,
            deploymentId: deploymentIdFromFingerprint(fingerprint),
          });
        },
        origin: "https://mdm.cli.test",
        identity: { publicKey, fingerprint, algorithm: "Ed25519" },
        previousFingerprint: "sha256:old",
      }),
    );

    expect(captured).toEqual([
      {
        url: "https://services.test/v1/deployment/identity",
        authorization: "Bearer mtx_lic_cli_test",
        body: {
          origin: "https://mdm.cli.test",
          identity: { publicKey, fingerprint, algorithm: "Ed25519" },
          previousFingerprint: "sha256:old",
        },
      },
    ]);
  });
});
