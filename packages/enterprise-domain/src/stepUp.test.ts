import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  STEP_UP_ACTIONS,
  STEP_UP_METHODS,
  StepUpActionSchema,
  StepUpGrantResponse,
  StepUpMethodSchema,
  StepUpPasskeyStarted,
  StepUpRequired,
} from "./stepUp.ts";

const decodeAction = Schema.decodeUnknownSync(StepUpActionSchema);

describe("step-up contract", () => {
  it("accepts every catalogued action and nothing else", () => {
    for (const action of STEP_UP_ACTIONS) expect(decodeAction(action)).toBe(action);

    expect(() => decodeAction("certificate-revoke")).toThrow();
  });

  it("keeps the certificate upload prompt in the catalogue", () => {
    expect(STEP_UP_ACTIONS).toContain("certificate-upload");
  });

  it("validates the passkey start payload the API promises", () => {
    const started = {
      stepUpToken: "token",
      expiresAtMillis: 1_700_000_000_000,
      options: { challenge: "abc", rpId: "mattrax.app" },
    };

    expect(Schema.decodeUnknownSync(StepUpPasskeyStarted)(started)).toEqual(started);
    expect(() =>
      Schema.decodeUnknownSync(StepUpPasskeyStarted)({
        ...started,
        expiresAtMillis: 1.5,
      }),
    ).toThrow();
    expect(() =>
      Schema.decodeUnknownSync(StepUpPasskeyStarted)({
        ...started,
        options: new Map(),
      }),
    ).toThrow();
  });

  it("decodes a grant with a catalogued method", () => {
    expect(
      Schema.decodeUnknownSync(StepUpGrantResponse)({
        grant: "grant",
        expiresAtMillis: 1,
        method: "passkey",
      }).method,
    ).toBe("passkey");
    expect(() =>
      Schema.decodeUnknownSync(StepUpGrantResponse)({
        grant: "grant",
        expiresAtMillis: 1,
        method: "sms",
      }),
    ).toThrow();
  });

  it("keeps the required failure decodable by the browser", () => {
    const required = Schema.decodeUnknownSync(StepUpRequired)({
      _tag: "StepUpRequired",
      message: "Confirm this action.",
      action: "certificate-upload",
      methods: [...STEP_UP_METHODS],
    });

    expect(required.action).toBe("certificate-upload");
    expect(Schema.decodeUnknownSync(StepUpMethodSchema)("totp")).toBe("totp");
  });
});
