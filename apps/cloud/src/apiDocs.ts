/**
 * GET /api/docs: the static Scalar API reference shell.
 *
 * The bundle must stay pinned. A floating tag such as `@latest` lets any future
 * (or compromised) release execute on the API origin, where it can read the
 * dashboard session and every same-origin `/api` response. The version and
 * Subresource Integrity hash therefore change together.
 *
 * To update, fetch the standalone bundle and recompute the hash:
 *
 *   v=<version>
 *   curl -fsSL "https://cdn.jsdelivr.net/npm/@scalar/api-reference@$v/dist/browser/standalone.js" \
 *     | openssl dgst -sha384 -binary | openssl base64 -A
 *
 * jsDelivr is immutable for a versioned URL, so the hash stays valid. Check the
 * URL returns 200 without a redirect: a missing file path redirects to another
 * bundle and would make the pinned path misleading.
 */
export const API_DOCS_SCALAR_VERSION = "1.85.0";

export const API_DOCS_SCALAR_URL = `https://cdn.jsdelivr.net/npm/@scalar/api-reference@${API_DOCS_SCALAR_VERSION}/dist/browser/standalone.js`;

export const API_DOCS_SCALAR_INTEGRITY =
  "sha384-AFQZ3EtrUL5WZ6bmH4IJDGTnipFpTk1ot4TwMFuHfnV6KGSF31Q2aXGNuyhu0nNZ";

/** The bootstrap only reads the local OpenAPI document. */
export const API_DOCS_SCALAR_BOOTSTRAP =
  'window.Scalar.createApiReference("#api-reference", { url: "/api/openapi.json" });';

export const apiDocsHtml = `<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <title>Mattrax Cloud API</title>
    <meta name="viewport" content="width=device-width, initial-scale=1" />
  </head>
  <body>
    <div id="api-reference"></div>
    <script
      src="${API_DOCS_SCALAR_URL}"
      integrity="${API_DOCS_SCALAR_INTEGRITY}"
      crossorigin="anonymous"
    ></script>
    <script>
      ${API_DOCS_SCALAR_BOOTSTRAP}
    </script>
  </body>
</html>`;
