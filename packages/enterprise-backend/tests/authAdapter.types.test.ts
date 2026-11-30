import type { AppAuthCompletion, AppAuthSession, AuthClaims } from "@mattrax/enterprise-domain";
import { Http } from "@yielded/auth";
import { Effect, Layer } from "effect";
import { describe, expectTypeOf, it } from "vitest";
import type { AppAuthApi, AppAuthService } from "../src/Account/auth.ts";

describe("auth adapter boundary", () => {
  it("binds completion claims to the application contract", () => {
    expectTypeOf<
      Parameters<AppAuthCompletion["prepare"]>[0]["claims"]
    >().toEqualTypeOf<AuthClaims>();
  });

  it("binds passkey extension keys to their real services", () => {
    expectTypeOf<
      AppAuthService["strategies"]["registration"]["RegistrationAuthority"]["Service"]
    >().not.toBeNever();
    expectTypeOf<
      AppAuthService["strategies"]["passkey"]["SessionClaims"]["Service"]
    >().not.toBeNever();
  });

  it("exposes the concrete session API to consumers", () => {
    expectTypeOf<Effect.Success<AppAuthService>>().toEqualTypeOf<AppAuthApi>();
    expectTypeOf<
      Effect.Success<ReturnType<AppAuthApi["verifySession"]>>
    >().toEqualTypeOf<AppAuthSession>();
  });
});

/**
 * Compile-time contract checks; nothing below runs. These fail the repository
 * typecheck if the adapter widens back to `any` or a wrong claims type.
 */
const typeAssertions = (appAuth: AppAuthService, completion: AppAuthCompletion) => [
  appAuth.strategies.registration.RegistrationAuthority,
  appAuth.strategies.passkey.SessionClaims,
  appAuth.sessions.completionLayer,
  appAuth.layer,
  Http.make(appAuth, { origin: "https://app.test" }),
  completion.prepare({
    evidence: null as never,
    requirement: null as never,
    claims: { name: "Ada", email: "ada@example.com", emailVerified: true },
  }),
  completion.prepare({
    evidence: null as never,
    requirement: null as never,
    // @ts-expect-error the completion service accepts only application claims
    claims: { name: "Ada", email: "ada@example.com" },
  }),
  // @ts-expect-error only the strategies this backend binds are exposed
  appAuth.strategies.unknown,
  Layer.effect(
    appAuth.strategies.registration.RegistrationAuthority,
    // @ts-expect-error a stub that is not a passkey registration writer cannot satisfy the key
    Effect.succeed({}),
  ),
];

void typeAssertions;
