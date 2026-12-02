// Bans `export … from` re-exports outside a package's declared entry points.
//
// A re-export makes a symbol resolvable through a module that does not define
// it, so readers and agents cannot tell where the value lives or which code a
// change affects. Import from the defining module instead.
//
// The allowlist exists only for genuine public entry points: a package's
// `package.json` exports and the few generated or runtime entry documents that
// must publish a surface. It is configured in the root `oxlint.config.ts`.
// oxlint-disable unicorn/prefer-string-raw
import { ratcheted } from "../../design-system/lib/ratchet.ts";
import type { Node } from "../../design-system/lib/ast.ts";
import type { Visitor } from "../../design-system/lib/ratchet.ts";

interface Options {
  /** Glob patterns for entry-point files that may define a public surface. */
  allow?: string[];
}

const patterns = new Map<string, RegExp>();

function toRegExp(pattern: string) {
  const cached = patterns.get(pattern);
  if (cached) {
    return cached;
  }
  let source = "^";
  for (let index = 0; index < pattern.length; index++) {
    const character = pattern[index] ?? "";
    if (character === "*") {
      if (pattern[index + 1] === "*") {
        source += ".*";
        index++;
      } else {
        source += "[^/]*";
      }
    } else if (character === "?") {
      source += "[^/]";
    } else {
      source += character.replaceAll(/[$()*+.?[\\\]^{|}]/g, "\\$&");
    }
  }
  const expression = new RegExp(`${source}$`);
  patterns.set(pattern, expression);
  return expression;
}

const MESSAGE =
  "Re-exports hide where a symbol is defined. Import it from the defining module, or export it from that package's entry point. Only declared entry points may re-export.";

export const noReexports = ratcheted<Options>(
  {
    allow: { items: { type: "string" }, type: "array" },
  },
  (file, { allow = [] }, report): Visitor => {
    if (allow.some((pattern) => toRegExp(pattern).test(file))) {
      return {};
    }
    const check = (node: Node) => {
      // `export { a, b }` without a source exports local bindings and is fine.
      if (!node.source) {
        return;
      }
      report({ message: MESSAGE, node: node.source });
    };
    return {
      ExportAllDeclaration: check,
      ExportNamedDeclaration: check,
    };
  },
);
