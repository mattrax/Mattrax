import { describe, it } from "vite-plus/test";
import { RuleTester } from "vite-plus/lint/plugins-dev";
import { noComponentCssImportRule } from "./index.ts";

RuleTester.describe = describe;
RuleTester.it = it;

const tester = new RuleTester({ languageOptions: { parserOptions: { lang: "tsx" } } });
const error = { messageId: "componentCss" };

tester.run("landing/no-component-css-import", noComponentCssImportRule, {
  valid: [
    {
      filename: "apps/landing/src/App.tsx",
      code: 'import "~/styles/app.css";',
    },
    {
      filename: "apps/landing/src/components/example.tsx",
      code: 'import "~/styles/app.css?inline";',
    },
    {
      filename: "apps/landing/src/components/example.tsx",
      code: 'import { cn } from "@mattrax/ui";',
    },
  ],
  invalid: [
    {
      filename: "apps/landing/src/components/example.tsx",
      code: 'import "./example.css";',
      errors: [error],
    },
    {
      filename: "apps/landing/src/components/example.tsx",
      code: 'import "@mattrax/ui/styles.css";',
      errors: [error],
    },
    {
      filename: "apps/landing/src/components/example.tsx",
      code: 'void import("./example.css");',
      errors: [error],
    },
    {
      filename: "apps/landing/src/components/example.tsx",
      code: 'export * from "./example.css";',
      errors: [error],
    },
  ],
});
