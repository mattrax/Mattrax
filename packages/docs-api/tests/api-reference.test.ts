import { describe, expect, it } from "vitest";
import { OpenApi } from "effect/http-api";
import { Http } from "@mattrax/enterprise-domain";
import { servedApiRoot } from "../../../apps/cloud/src/api-root.ts";
import { renderRestReference } from "../src/reference.ts";

const methodNames = ["get", "put", "post", "delete", "options", "head", "patch", "trace"] as const;

/** The operation keys the served OpenAPI document exposes. */
const servedOperations = (): ReadonlyArray<string> => {
  const document = OpenApi.fromApi(servedApiRoot);
  const operations: string[] = [];

  for (const [path, item] of Object.entries(document.paths)) {
    for (const method of methodNames)
      if (item[method]) operations.push(`${method.toUpperCase()} ${path}`);
  }

  return operations;
};

/** The operation headings the generated reference actually rendered. */
const renderedOperations = (reference: string): ReadonlyArray<string> =>
  [...reference.matchAll(/^### `([A-Z]+) (.+)`$/gm)].map((match) => `${match[1]} ${match[2]}`);

describe("generated API reference", () => {
  it("renders every operation served by the API", () => {
    const rendered = renderedOperations(renderRestReference()).toSorted();
    const served = [...servedOperations()].sort();

    expect(rendered).toEqual(served);
  });

  it("serves exactly the shared root plus the OpenAPI-excluded Apple MDM group", () => {
    const served = Object.keys(servedApiRoot.groups).sort();
    const expected = [...Object.keys(Http.enterpriseApiRoot.groups), "AppleDM"].sort();

    expect(served).toEqual(expected);
  });

  it("renders tagged errors with their message and structured fields", () => {
    const reference = renderRestReference();

    // Not just the `$ref` name: the precondition error carries the current row.
    expect(reference).toContain("`EnterprisePreconditionFailed`");
    expect(reference).toContain("`expectedUpdatedAt?: string \\| null`");
    expect(reference).toContain(
      "`current: { id: string, name: string, updatedAt: string, record?: value \\| null }`",
    );
    // A structured field on a teardown error.
    expect(reference).toContain("`step: string`");
    // The auth transport error carries its reason union.
    expect(reference).toMatch(/`TransportFailure` — `reason: /);
  });
});
