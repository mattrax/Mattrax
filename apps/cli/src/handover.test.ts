import { Effect } from "effect";
import { beforeAll, describe, expect, it } from "vitest";
import { DeploymentId, sealWithPassphrase, TenantId } from "@mattrax/crypto";
import { encodeCutoverArchive } from "@mattrax/enterprise-domain";
import type { CutoverPayload } from "@mattrax/enterprise-domain";
import { decodeMattraxArchive } from "./handover.ts";
import type { BadPassphrase, MalformedArchive } from "./failure.ts";

/**
 * Fixed vector documented in docs/manage/devices.md. The envelope uses the
 * production work factor and a random salt/nonce generated once; it is a file
 * fixture, not a deterministic KDF vector, but it proves the shipped command
 * opens what the server writes.
 */
const TEST_VECTOR_PASSPHRASE = "mattrax-test-vector-passphrase";

const TEST_VECTOR = JSON.stringify({
  version: 1,
  kdf: {
    name: "PBKDF2",
    hash: "SHA-256",
    iterations: 600000,
    salt: "FDBLTH8GFKKKV96LErlAxA==",
  },
  cipher: { name: "AES-GCM", iv: "TmbgporKfT9oXc4x" },
  ciphertext:
    "eLaH9yyGPJizYHlwXgvEa2I8Jx6pKlsUe2aMopY/8FCKwwepgplhFqDswBpysIFvHEcc0P56R5YgHyVTX/hI0++4yvIVOuGI4z8LeVc=",
});

const CUTOVER_PASSPHRASE = "mattrax-cutover-test-passphrase";

/** The smallest payload the cutover decoder accepts. */
const cutoverPayload = (): CutoverPayload => ({
  version: 1,
  exportedAt: "2026-01-01T00:00:00.000Z",
  source: {
    tenantId: TenantId.fromParam("tn_tenant-1"),
    slug: "acme",
    name: "Acme",
    origin: "https://mdm.example.com",
    deploymentId: DeploymentId.fromParam("dep_dp_source"),
  },
  sections: [],
});

const decode = (text: string, passphrase: string) =>
  Effect.runPromise(decodeMattraxArchive(text, passphrase));

const decodeFailure = (text: string, passphrase: string) =>
  Effect.runPromise(Effect.flip(decodeMattraxArchive(text, passphrase)));

describe("handover archive CLI decoding", () => {
  // The archive is read-only; seal it once for the whole file.
  let cutoverArchive: string;

  beforeAll(async () => {
    cutoverArchive = (
      await encodeCutoverArchive({
        payload: cutoverPayload(),
        passphrase: CUTOVER_PASSPHRASE,
        iterations: 10_000,
      })
    ).archive;
  });

  it("opens a cutover archive with the right passphrase", async () => {
    const decoded = await decode(cutoverArchive, CUTOVER_PASSPHRASE);

    expect(decoded.kind).toBe("cutover");
    if (decoded.kind !== "cutover") return;
    expect(decoded.payload.source.slug).toBe("acme");
  });

  it("reports a cutover wrong passphrase as BadPassphrase", async () => {
    const failure: BadPassphrase | MalformedArchive = await decodeFailure(
      cutoverArchive,
      "not the passphrase",
    );

    expect(failure._tag).toBe("BadPassphrase");
  });

  it("reports a tampered cutover payload as MalformedArchive", async () => {
    const envelope = JSON.parse(cutoverArchive) as { payload: string };
    const index = Math.floor(envelope.payload.length / 2);
    const flipped =
      envelope.payload.slice(0, index) +
      (envelope.payload[index] === "A" ? "B" : "A") +
      envelope.payload.slice(index + 1);

    const failure: BadPassphrase | MalformedArchive = await decodeFailure(
      JSON.stringify({ ...envelope, payload: flipped }),
      CUTOVER_PASSPHRASE,
    );

    expect(failure._tag).toBe("MalformedArchive");
  });

  it("opens the documented test vector", async () => {
    const decoded = await decode(TEST_VECTOR, TEST_VECTOR_PASSPHRASE);

    expect(decoded).toEqual({
      kind: "handover",
      document: { format: "mattrax.device-handover", version: 1, devices: [] },
    });
  });

  it("reports a wrong passphrase as BadPassphrase", async () => {
    const failure: BadPassphrase | MalformedArchive = await decodeFailure(TEST_VECTOR, "wrong");

    expect(failure._tag).toBe("BadPassphrase");
    expect(failure.message).toBe("The passphrase is incorrect or the archive has been modified");
  });

  it("reports a malformed archive as MalformedArchive", async () => {
    const failure: BadPassphrase | MalformedArchive = await decodeFailure(
      "not json",
      TEST_VECTOR_PASSPHRASE,
    );

    expect(failure._tag).toBe("MalformedArchive");
    expect(failure.message).toBe("The file is not a Mattrax JSON archive.");
  });

  it("does not blame the passphrase for a damaged envelope", async () => {
    const failure: BadPassphrase | MalformedArchive = await decodeFailure(
      JSON.stringify({ version: 1, kdf: { name: "PBKDF2" } }),
      TEST_VECTOR_PASSPHRASE,
    );

    expect(failure._tag).toBe("MalformedArchive");
  });

  it.each([
    ["null cipher", { cipher: null }],
    ["numeric ciphertext", { ciphertext: 42 }],
    ["missing salt", { kdf: { name: "PBKDF2", hash: "SHA-256", iterations: 600_000 } }],
  ])("reports a malformed envelope shape: %s", async (_name, override) => {
    const failure: BadPassphrase | MalformedArchive = await decodeFailure(
      JSON.stringify({ ...JSON.parse(TEST_VECTOR), ...override }),
      TEST_VECTOR_PASSPHRASE,
    );

    expect(failure._tag).toBe("MalformedArchive");
  });

  it("round-trips a freshly sealed handover document", async () => {
    const document = {
      format: "mattrax.device-handover",
      version: 1,
      devices: [{ serial: "C02XYZ", secretKinds: ["bootstrap_token"] }],
    };
    const envelope = await sealWithPassphrase(TEST_VECTOR_PASSPHRASE, JSON.stringify(document), {
      iterations: 100_000,
    });

    await expect(decode(JSON.stringify(envelope), TEST_VECTOR_PASSPHRASE)).resolves.toEqual({
      kind: "handover",
      document,
    });
  });
});
