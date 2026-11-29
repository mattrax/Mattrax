import { HttpApi, OpenApi } from "effect/http-api";
import { appleMdmApi } from "@mattrax/dm-apple";
import { enterpriseApiRoot } from "@mattrax/enterprise-domain";
import { version } from "../package.json" with { type: "json" };

type EnterpriseApiRootGroups =
  typeof enterpriseApiRoot extends HttpApi.HttpApi<string, infer Groups> ? Groups : never;

/**
 * The complete API served by the Cloud API, including the Apple MDM group.
 *
 * `AppleDM` is annotated as excluded from OpenAPI, so it does not add
 * operations to `/api/openapi.json`. Keep this composition importable (rather
 * than inline in `app.ts`) so tests can compare the served contract with the
 * generated reference.
 *
 * The explicit annotation keeps the composed generic type out of the emitted
 * declaration; inference alone exceeds TypeScript's serialisation limit.
 */
export const servedApiRoot: HttpApi.HttpApi<
  "Mattrax",
  EnterpriseApiRootGroups | typeof appleMdmApi
> = enterpriseApiRoot.add(appleMdmApi).annotateMerge(
  OpenApi.annotations({
    title: "Mattrax Cloud API",
    version,
    description: "The Mattrax Cloud API",
    servers: [{ url: "/" }],
  }),
);
