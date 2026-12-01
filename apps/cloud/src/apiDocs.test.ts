import { describe, expect, it } from "vitest";
import {
  API_DOCS_SCALAR_BOOTSTRAP,
  API_DOCS_SCALAR_INTEGRITY,
  API_DOCS_SCALAR_URL,
  API_DOCS_SCALAR_VERSION,
  apiDocsHtml,
} from "./apiDocs.js";

const externalScripts = (html: string) =>
  [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"[^>]*>/g)].map((match) => match[0]);

describe("API docs page", () => {
  it("loads an exact Scalar version instead of a floating tag", () => {
    expect(API_DOCS_SCALAR_VERSION).toMatch(/^\d+\.\d+\.\d+$/);
    expect(API_DOCS_SCALAR_URL).toBe(
      `https://cdn.jsdelivr.net/npm/@scalar/api-reference@${API_DOCS_SCALAR_VERSION}/dist/browser/standalone.js`,
    );
    expect(API_DOCS_SCALAR_URL).not.toContain("@latest");
    expect(apiDocsHtml).not.toContain("@latest");
  });

  it("pins the third-party bundle with a sha384 SRI hash", () => {
    const scripts = externalScripts(apiDocsHtml);

    expect(scripts).toHaveLength(1);
    expect(scripts[0]).toContain(`src="${API_DOCS_SCALAR_URL}"`);
    expect(scripts[0]).toContain(`integrity="${API_DOCS_SCALAR_INTEGRITY}"`);
    expect(scripts[0]).toContain('crossorigin="anonymous"');
    expect(API_DOCS_SCALAR_INTEGRITY).toMatch(/^sha384-[A-Za-z0-9+/]{64}$/);
  });

  it("loads the Scalar bundle before the inline bootstrap", () => {
    expect(apiDocsHtml.indexOf(API_DOCS_SCALAR_URL)).toBeLessThan(
      apiDocsHtml.indexOf(API_DOCS_SCALAR_BOOTSTRAP),
    );
  });

  it("initializes Scalar against the local OpenAPI document", () => {
    expect(apiDocsHtml).toContain('id="api-reference"');
    expect(apiDocsHtml).toContain(API_DOCS_SCALAR_BOOTSTRAP);
    expect(apiDocsHtml).toContain('url: "/api/openapi.json"');
  });
});
