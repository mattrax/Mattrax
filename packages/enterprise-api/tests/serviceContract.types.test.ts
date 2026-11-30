import { Effect } from "effect";
import type { HttpServerRequest } from "effect/http/HttpServerRequest";
import type {
  EnterpriseServiceContract,
  EnterpriseServiceContractIsExhaustive,
} from "@mattrax/enterprise-domain";
import { describe, expect, it } from "vitest";

/**
 * Compile-time regression coverage for the RPC contract. The functions are
 * never called; `tsc` is the assertion, and every `@ts-expect-error` must keep
 * matching a real failure (an unused directive fails the build).
 */
const contractNameChecks = (service: EnterpriseServiceContract<never>) => {
  // @ts-expect-error a method that is not in the closed EnterpriseServiceMethod union
  void service.notAnEnterpriseMethod;

  // @ts-expect-error the method exists, but its payload type is wrong
  void service.createTenant({} as HttpServerRequest, { name: 123, slug: "acme" });

  // @ts-expect-error a tenant id is a string, not a number
  void service.getPolicy({} as HttpServerRequest, 123, "policy-1");

  // @ts-expect-error the method needs the policy id argument
  void service.getPolicy({} as HttpServerRequest, "tenant-1");

  // @ts-expect-error the method does not take a fifth argument
  void service.getPolicy({} as HttpServerRequest, "tenant-1", "policy-1", "extra");
};

const contractResultChecks = () => {
  const wrongSuccess: EnterpriseServiceContract<never>["me"] = () =>
    // @ts-expect-error the endpoint declares the account shell, not an arbitrary object
    Effect.succeed({ notTheAccountShell: true });

  // @ts-expect-error a method cannot answer with an unrelated success type
  const wrongMethod: EnterpriseServiceContract<never>["getPolicy"] = (
    _request: HttpServerRequest,
    _tenantId: string,
    _policyId: string,
  ) => Effect.succeed({ wrong: true });

  return { wrongSuccess, wrongMethod };
};

const exhaustive: EnterpriseServiceContractIsExhaustive = true;

describe("enterprise service contract", () => {
  it("is enforced at compile time", () => {
    expect(exhaustive).toBe(true);
    expect(contractNameChecks).toBeTypeOf("function");
    expect(contractResultChecks).toBeTypeOf("function");
  });
});
