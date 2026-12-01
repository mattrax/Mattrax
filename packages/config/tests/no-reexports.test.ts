import { RuleTester } from "oxlint/plugins-dev";
import { describe, it } from "vitest";
import { noReexports } from "../architecture/rules/no-reexports.ts";

RuleTester.describe = describe;
RuleTester.it = it;

const tester = new RuleTester({ languageOptions: { parserOptions: { lang: "ts" } } });

// ratcheted uses the repository's local AST/Context shapes; at this single test
// boundary, assert the shape RuleTester expects. Runtime unchanged.
// oxlint-disable-next-line quality/no-chained-type-assertions
const rule = noReexports as unknown as Parameters<typeof tester.run>[1];

const allow = { allow: ["packages/*/src/index.ts"] };

tester.run("architecture/no-reexports", rule, {
  valid: [
    // A package entry point is the one place a public surface is declared.
    {
      code: 'export * from "./device.js";',
      filename: "packages/mdm-core/src/index.ts",
      options: [allow],
    },
    {
      code: 'export { Device } from "./Device.js";',
      filename: "packages/mdm-core/src/index.ts",
      options: [allow],
    },
    // Exporting local bindings is not a re-export.
    {
      code: "const answer = 42; export { answer };",
      filename: "packages/mdm-core/src/answer.ts",
      options: [allow],
    },
    {
      code: 'import { Device } from "./Device.js"; export const device = Device;',
      filename: "packages/mdm-core/src/answer.ts",
      options: [allow],
    },
  ],
  invalid: [
    {
      code: 'export * from "./device.js";',
      filename: "packages/mdm-core/src/barrel.ts",
      options: [allow],
      errors: [{ message: message() }],
    },
    {
      code: 'export { Device } from "./Device.js";',
      filename: "apps/web/src/lib/devices.ts",
      options: [allow],
      errors: [{ message: message() }],
    },
    {
      code: 'export type { Device } from "./Device.js";',
      filename: "apps/web/src/lib/devices.ts",
      options: [allow],
      errors: [{ message: message() }],
    },
    {
      code: 'export type * from "@mattrax/enterprise-domain/client";',
      filename: "apps/web/src/lib/enterprise/index.ts",
      options: [allow],
      errors: [{ message: message() }],
    },
    {
      code: 'export * as Http from "./Http/index.js";',
      filename: "packages/enterprise-domain/src/enterprise.ts",
      options: [allow],
      errors: [{ message: message() }],
    },
  ],
});

function message() {
  return "Re-exports hide where a symbol is defined. Import it from the defining module, or export it from that package's entry point. Only declared entry points may re-export.";
}
