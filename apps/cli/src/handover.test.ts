import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { sealWithPassphrase } from "@mattrax/crypto";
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

const decode = (text: string, passphrase: string) =>
  Effect.runPromise(decodeMattraxArchive(text, passphrase));

const decodeFailure = (text: string, passphrase: string) =>
  Effect.runPromise(Effect.flip(decodeMattraxArchive(text, passphrase)));

describe("handover archive CLI decoding", () => {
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
