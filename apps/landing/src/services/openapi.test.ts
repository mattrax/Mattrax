import { expect, it } from "vite-plus/test";
import { openApi30Spec } from "./openapi";

// The Rust SDK in crates/services-sdk is generated from this file. Run
// `pnpm --filter @mattrax/landing test -u` to update it after an API change,
// then regenerate the SDK (see crates/services-sdk/README.md).
it("matches the committed OpenAPI document for the Rust SDK", async () => {
  await expect(JSON.stringify(openApi30Spec(), null, 2) + "\n").toMatchFileSnapshot(
    "../../../../crates/services-sdk/openapi.json",
  );
});
