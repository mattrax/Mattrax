import path from "node:path";
import { definePlugin, defineRule } from "vite-plus/lint/plugins";
import type { ESTree } from "vite-plus/lint/plugins";

const LANDING_SRC_MARKER = "apps/landing/src/";

/** Strip Vite import queries such as `?inline` or `?raw`. */
const stripQuery = (source: string) => source.split(/[?#]/, 1)[0] ?? source;

/** Ban component stylesheets in the landing app; only src/styles/app.css is allowed. */
export const noComponentCssImportRule = defineRule({
  meta: {
    type: "problem",
    docs: {
      description:
        "Disallow importing component CSS files in apps/landing; use Tailwind utilities and only import the global src/styles/app.css entry.",
    },
    messages: {
      componentCss:
        "Import styles from Tailwind utilities instead of '{{source}}'. Only the global src/styles/app.css entry may be imported in the landing app.",
    },
  },
  create(context) {
    const filename = context.filename.replaceAll("\\", "/");
    const markerIndex = filename.lastIndexOf(LANDING_SRC_MARKER);
    const landingSrc =
      markerIndex === -1
        ? null
        : path.resolve(filename.slice(0, markerIndex), "apps/landing/src");
    const allowedStylesheet =
      landingSrc === null ? null : path.normalize(path.resolve(landingSrc, "styles/app.css"));

    const isAllowedStylesheet = (source: string): boolean => {
      if (landingSrc === null || allowedStylesheet === null) return false;
      const clean = stripQuery(source);
      const resolved = clean.startsWith("~/")
        ? path.resolve(landingSrc, clean.slice(2))
        : clean.startsWith(".")
          ? path.resolve(path.dirname(context.filename), clean)
          : path.isAbsolute(clean)
            ? path.normalize(clean)
            : null;
      return resolved !== null && path.normalize(resolved) === allowedStylesheet;
    };

    const checkSource = (source: ESTree.Node | null | undefined, reportNode: ESTree.Node) => {
      if (!source || source.type !== "Literal" || typeof source.value !== "string") return;
      const specifier = source.value;
      if (!stripQuery(specifier).endsWith(".css") || isAllowedStylesheet(specifier)) return;
      context.report({ node: reportNode, messageId: "componentCss", data: { source: specifier } });
    };

    return {
      ImportDeclaration(node) {
        checkSource(node.source, node);
      },
      ExportNamedDeclaration(node) {
        if (node.source) checkSource(node.source, node.source);
      },
      ExportAllDeclaration(node) {
        checkSource(node.source, node.source);
      },
      ImportExpression(node) {
        checkSource(node.source, node);
      },
    };
  },
});

export default definePlugin({
  meta: { name: "landing" },
  rules: {
    "no-component-css-import": noComponentCssImportRule,
  },
});
