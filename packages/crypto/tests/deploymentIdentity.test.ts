import { describe, expect, it } from "vitest";
import {
  deploymentIdFromFingerprint,
  deploymentKeyFingerprint,
  deploymentRequestMessage,
  deploymentRequestTimestampFresh,
  exportDeploymentPrivateKey,
  exportDeploymentPublicKey,
  generateDeploymentKeyPair,
  isDeploymentKeyFingerprint,
  isDeploymentPublicKey,
  signDeploymentRequest,
  verifyDeploymentRequest,
} from "../src/deploymentIdentity.ts";

const request = {
  method: "POST",
  path: "/api/platform/billing/usage",
  timestamp: "1764547200",
  body: JSON.stringify({ origin: "https://deploy.test", deviceCount: 4, tenantCount: 1 }),
};

const pair = async () => {
  const keys = await generateDeploymentKeyPair();
  const publicKey = await exportDeploymentPublicKey(keys.publicKey);
  const privateKey = await exportDeploymentPrivateKey(keys.privateKey);
  const fingerprint = await deploymentKeyFingerprint(publicKey);

  return { keys, publicKey, privateKey, fingerprint };
};

describe("deployment identity keys", () => {
  it("generates a stable Ed25519 fingerprint and analytics id", async () => {
    const identity = await pair();
    const again = await deploymentKeyFingerprint(identity.publicKey);

    expect(identity.keys.privateKey.algorithm).toMatchObject({ name: "Ed25519" });
    expect(identity.publicKey).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(isDeploymentPublicKey(identity.publicKey)).toBe(true);
    expect(isDeploymentKeyFingerprint(identity.fingerprint)).toBe(true);
    expect(again).toBe(identity.fingerprint);
    expect(deploymentIdFromFingerprint(identity.fingerprint)).toBe(
      `dp_${identity.fingerprint.slice("sha256:".length)}`,
    );
  });

  it("uses different fingerprints for different keys", async () => {
    const first = await pair();
    const second = await pair();

    expect(first.fingerprint).not.toBe(second.fingerprint);
  });

  it("signs a canonical request and rejects changed bodies, paths and signatures", async () => {
    const identity = await pair();
    const signature = await signDeploymentRequest(identity.privateKey, request);

    await expect(verifyDeploymentRequest(identity.publicKey, request, signature)).resolves.toBe(
      true,
    );

    await expect(
      verifyDeploymentRequest(
        identity.publicKey,
        { ...request, body: request.body.replace("4", "5") },
        signature,
      ),
    ).resolves.toBe(false);

    await expect(
      verifyDeploymentRequest(
        identity.publicKey,
        { ...request, path: "/api/platform/billing/heartbeat" },
        signature,
      ),
    ).resolves.toBe(false);

    const tampered = `${signature[0] === "A" ? "B" : "A"}${signature.slice(1)}`;

    await expect(verifyDeploymentRequest(identity.publicKey, request, tampered)).resolves.toBe(
      false,
    );
  });

  it("binds the version, method and timestamp into the message", async () => {
    const message = await deploymentRequestMessage(request);

    expect(message.startsWith("mattrax-deployment.v1\nPOST\n")).toBe(true);
    expect(message).toContain(request.timestamp);
    await expect(deploymentRequestMessage({ ...request, method: "get" })).resolves.toBe(
      message.replace("\nPOST\n", "\nGET\n"),
    );
  });

  it("accepts only a bounded clock skew", () => {
    const now = 1_764_547_200_000;

    expect(deploymentRequestTimestampFresh("1764547200", now)).toBe(true);
    expect(deploymentRequestTimestampFresh("1764547500", now)).toBe(true);
    expect(deploymentRequestTimestampFresh("1764546900", now)).toBe(true);
    expect(deploymentRequestTimestampFresh("1764546899", now)).toBe(false);
    expect(deploymentRequestTimestampFresh("not-a-time", now)).toBe(false);
  });
});
