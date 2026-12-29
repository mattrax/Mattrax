import cloudflare from "@cloudflare/oxlint-config/vite-plus";
import { defineConfig } from "vite-plus";

/**
 * Rules the Cloudflare preset enables for React. This repository renders with
 * Solid, whose JSX uses class, tabindex and different semantics, so the React
 * rules do not apply.
 */
const reactRulesOff = Object.fromEntries(
  Object.keys(cloudflare.rules ?? {})
    .filter((rule) => rule.startsWith("react/") || rule === "@nkzw/require-use-effect-arguments")
    .map((rule) => [rule, "off"]),
);

export default defineConfig({
  lint: {
    extends: [cloudflare],
    env: cloudflare.env,
    // Typechecking runs as its own workspace command; type-aware lint rules
    // still receive type information from the compiler.
    options: { ...cloudflare.options, typeCheck: false },
    jsPlugins: [...(cloudflare.jsPlugins ?? []), "./packages/tools/oxlint/landing/index.ts"],
    ignorePatterns: [
      ...cloudflare.ignorePatterns,
      "**/dist/**",
      "**/.cloudflare/**",
      "**/doc_build/**",
      "**/target/**",
      "**/test-results/**",
      "**/playwright-report/**",
      "**/*.tsbuildinfo",
      "**/cloudflare.config.d.ts",
      "packages/api/src/generated/**",
    ],
    rules: {
      ...reactRulesOff,
      // The repository writes single-statement blocks without braces and plain
      // array types; rewriting them would churn the whole codebase.
      curly: "off",
      "typescript/array-type": "off",
      // instanceof is used for exact local/platform objects (Element, etc.).
      "@nkzw/no-instanceof": "off",
      // Solid components define callbacks next to the JSX they serve.
      "unicorn/consistent-function-scoping": "off",
      // Parsing untrusted payloads narrows values at boundaries whose invariants
      // the type-aware rule cannot evaluate; quality/no-chained-type-assertions
      // still bans type laundering.
      "typescript/no-unsafe-type-assertion": "off",
    },
    overrides: [
      {
        files: ["**/scripts/**/*.{js,mjs,cjs,ts}"],
        rules: { "no-console": "off" },
      },
      {
        files: ["**/cloudflare.config.ts"],
        rules: { "import/no-namespace": "off" },
      },
      {
        files: [
          "apps/landing/src/analytics/analytics.ts",
          "apps/mattrax/web/src/components/app-error-fallback.tsx",
          "apps/landing/src/services/platform/platform.ts",
        ],
        rules: { "no-console": "off" },
      },
      {
        files: ["docs/.config/theme/index.tsx"],
        rules: { "import/export": "off" },
      },
      {
        // The test harness returns parsed JSON bodies and accepts effects with
        // any remaining service requirements, which tests provide themselves.
        files: ["apps/landing/src/services/test-support.ts"],
        rules: { "typescript/no-explicit-any": "off" },
      },
      {
        files: ["apps/landing/**/*.{ts,tsx,mts,cts,js,jsx,mjs,cjs}"],
        rules: { "landing/no-component-css-import": "error" },
      },
    ],
  },
});
