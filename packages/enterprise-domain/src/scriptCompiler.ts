import { parse } from "@babel/parser";

/**
 * Compile the TypeScript subset accepted for `typescript` scripts into the
 * JavaScript the on-device runtime evaluates.
 *
 * This module is server-only (it is exported as
 * `@mattrax/enterprise-domain/scriptCompiler` rather than from the browser
 * surface) because it carries a parser. The parser is used for two things:
 * rejecting syntax errors with line/column information, and locating the
 * TypeScript-only nodes that have to be erased. The emitted code is parsed
 * again as plain JavaScript before it is accepted, so a construct this module
 * failed to erase is rejected at save time instead of reaching a device.
 *
 * What is erased: type annotations, type parameters and arguments, interfaces,
 * type aliases, `declare` declarations, `as`/`satisfies` expressions and
 * non-null assertions. What is rejected because it has runtime semantics or
 * would need a module system: imports/exports, enums, namespaces, decorators,
 * constructor parameter properties and abstract members. Scripts are a single
 * file; the runtime exposes `console` and `mattrax`, not Node.
 *
 * This is not a type checker. Editors get types from `@mattrax/scripts`; the
 * server guarantees that what is stored is valid JavaScript.
 */

// The parser's AST is structural and untyped here; every use is guarded by
// the node's `type` discriminant and the small helpers below.
// oxlint-disable-next-line quality/no-unsafe-dictionary-type -- parser AST boundary
type Node = {
  readonly type: string;
  readonly start: number;
  readonly end: number;
  readonly [key: string]: unknown;
};

type Edit = { start: number; end: number };

export type ScriptCompileResult =
  | { readonly ok: true; readonly code: string }
  | { readonly ok: false; readonly problem: string };

const isNode = (value: unknown): value is Node =>
  typeof value === "object" &&
  value !== null &&
  typeof (value as Node).type === "string" &&
  typeof (value as Node).start === "number" &&
  typeof (value as Node).end === "number";

const CHILD_KEYS_TO_SKIP = new Set([
  "loc",
  "extra",
  "errors",
  "comments",
  "tokens",
  "leadingComments",
  "trailingComments",
  "innerComments",
]);

/** A short, operator-facing location for a source offset. */
const locationOf = (source: string, offset: number): string => {
  const before = source.slice(0, Math.max(0, offset));
  const line = before.split("\n").length;
  const column = before.length - before.lastIndexOf("\n");

  return `line ${line}, column ${column}`;
};

const parseMessage = (error: unknown): string =>
  error instanceof Error
    ? error.message.replace(/^SyntaxError:\s*/, "").replace(/\s*\(\d+:\d+\)$/, "")
    : "the body could not be parsed";

const parseError = (error: unknown): string => {
  if (!(error instanceof Error)) return "the body could not be parsed";

  const located = error as Error & { loc?: { line: number; column: number } };

  return located.loc
    ? `line ${located.loc.line}, column ${located.loc.column + 1}: ${parseMessage(error)}`
    : parseMessage(error);
};

/**
 * Remove a type annotation. The optional/definite marker immediately before
 * the colon (`a?: T`, `x!: T`) belongs to the annotation and has no
 * JavaScript meaning, so it is removed in the same edit.
 */
const annotationRange = (source: string, node: Node): Edit => {
  let start = node.start;

  while (start > 0 && /\s/.test(source[start - 1] ?? "")) start--;

  if (start > 0 && (source[start - 1] === "?" || source[start - 1] === "!")) start--;

  return { start, end: node.end };
};

/** Remove the `?` optional marker after a parameter or property name. */
const optionalMarker = (source: string, node: Node): Edit | null => {
  const marker = source[node.end];
  const before = source[node.end - 1];
  const at = marker === "?" ? node.end : before === "?" ? node.end - 1 : -1;

  return at >= 0 ? { start: at, end: at + 1 } : null;
};

/** Remove access/override modifiers from a class member, keeping `static`. */
const memberModifierEdits = (source: string, node: Node, keyStart: number): Edit[] => {
  const prefixStart = node.start;
  const prefix = source.slice(prefixStart, keyStart);
  const edits: Edit[] = [];

  if (node.static === true) {
    const match = /\bstatic\b/.exec(prefix);

    if (match) {
      const staticStart = prefixStart + match.index;
      const staticEnd = staticStart + match[0].length;
      // Keep the whitespace that separates `static` from the next token, so
      // removing `readonly`/`public` cannot produce `staticx`.
      const separator = source[staticEnd]?.match(/\s/) ? 1 : 0;

      if (staticStart > prefixStart) edits.push({ start: prefixStart, end: staticStart });
      if (staticEnd + separator < keyStart)
        edits.push({ start: staticEnd + separator, end: keyStart });
    } else {
      edits.push({ start: prefixStart, end: keyStart });
    }
  } else {
    edits.push({ start: prefixStart, end: keyStart });
  }

  return edits;
};

const visit = (
  source: string,
  node: Node,
  edits: Edit[],
  problems: string[],
): void => {
  const fail = (message: string) =>
    problems.push(`${locationOf(source, node.start)}: ${message}`);
  const remove = (start: number, end: number) => {
    if (end > start) edits.push({ start, end });
  };

  switch (node.type) {
    case "TSInterfaceDeclaration":
    case "TSTypeAliasDeclaration":
    case "TSDeclareFunction":
      remove(node.start, node.end);
      return;

    case "TSEnumDeclaration":
      fail("enums are not supported in scripts; use a const object instead");
      return;

    case "TSModuleDeclaration":
    case "TSImportEqualsDeclaration":
    case "TSExportAssignment":
    case "TSNamespaceExportDeclaration":
      fail("namespaces and import/export assignments are not supported in scripts");
      return;

    case "ImportDeclaration":
    case "ExportNamedDeclaration":
    case "ExportDefaultDeclaration":
    case "ExportAllDeclaration":
      fail("scripts are a single file and cannot import or export modules");
      return;

    case "TSTypeAnnotation":
      edits.push(annotationRange(source, node));
      return;

    case "TSTypeParameterDeclaration":
    case "TSTypeParameterInstantiation":
      remove(node.start, node.end);
      return;

    case "TSAsExpression":
    case "TSSatisfiesExpression":
      remove((node.expression as Node).end, node.end);
      visit(source, node.expression as Node, edits, problems);
      return;

    case "TSNonNullExpression":
      remove((node.expression as Node).end, node.end);
      visit(source, node.expression as Node, edits, problems);
      return;

    case "TSTypeAssertion":
      remove(node.start, (node.expression as Node).start);
      visit(source, node.expression as Node, edits, problems);
      return;

    case "TSInstantiationExpression":
      remove((node.expression as Node).end, node.end);
      visit(source, node.expression as Node, edits, problems);
      return;

    case "TSParameterProperty":
      fail("constructor parameter properties are not supported; declare the field separately");
      return;

    case "TSAbstractMethodDefinition":
    case "TSAbstractPropertyDefinition":
    case "TSDeclareMethod":
      fail("abstract and declare-only class members are not supported in scripts");
      return;

    case "TSIndexSignature":
      fail("index signatures are not supported in scripts");
      return;

    case "ClassAccessorProperty":
      fail("accessor fields are not supported in scripts");
      return;

    case "Decorator":
      fail("decorators are not supported in scripts");
      return;

    case "ClassProperty":
    case "ClassPrivateProperty": {
      if (node.abstract === true) {
        fail("abstract classes and members are not supported in scripts");
        return;
      }

      if (node.declare === true) {
        fail("declare class fields are not supported in scripts");
        return;
      }

      if (Array.isArray(node.decorators) && node.decorators.length > 0) {
        fail("decorators are not supported in scripts");
        return;
      }

      const key = node.key as Node;

      edits.push(...memberModifierEdits(source, node, key.start));

      const optional = optionalMarker(source, key);
      if (optional) edits.push(optional);

      if (node.typeAnnotation) visit(source, node.typeAnnotation as Node, edits, problems);
      if (node.value) visit(source, node.value as Node, edits, problems);
      if (node.computed === true) visit(source, key, edits, problems);

      return;
    }

    case "ClassMethod":
    case "ClassPrivateMethod": {
      if (node.abstract === true) {
        fail("abstract classes and members are not supported in scripts");
        return;
      }

      if (Array.isArray(node.decorators) && node.decorators.length > 0) {
        fail("decorators are not supported in scripts");
        return;
      }

      const key = node.key as Node;
      const prefix = source.slice(node.start, key.start);

      for (const match of prefix.matchAll(/\b(public|private|protected|override)\b/g)) {
        const start = node.start + (match.index ?? 0);
        edits.push({ start, end: start + match[0].length });
      }

      const optional = optionalMarker(source, key);
      if (optional) edits.push(optional);

      break;
    }

    case "ClassDeclaration":
    case "ClassExpression": {
      if (node.declare === true) {
        if (node.type === "ClassDeclaration") {
          remove(node.start, node.end);
          return;
        }

        fail("declare classes are not supported in scripts");
        return;
      }

      if (node.abstract === true) {
        fail("abstract classes are not supported in scripts");
        return;
      }

      if (Array.isArray(node.decorators) && node.decorators.length > 0) {
        fail("decorators are not supported in scripts");
        return;
      }

      if (Array.isArray(node.implements) && node.implements.length > 0) {
        const first = node.implements[0] as Node;
        const keyword = source.lastIndexOf("implements", first.start);

        if (keyword < 0) {
          fail("could not erase the class implements clause");
          return;
        }

        remove(keyword, (node.body as Node).start);
      }

      break;
    }

    case "VariableDeclaration": {
      if (node.declare === true) {
        remove(node.start, node.end);
        return;
      }

      break;
    }

    case "Identifier": {
      if (node.name === "this" && node.typeAnnotation) {
        fail("explicit 'this' parameters are not supported in scripts");
        return;
      }

      if (node.optional === true && !node.typeAnnotation) {
        const optional = optionalMarker(source, node);
        if (optional) edits.push(optional);
      }

      break;
    }

    default:
      break;
  }

  for (const [key, value] of Object.entries(node)) {
    if (CHILD_KEYS_TO_SKIP.has(key)) continue;

    if (Array.isArray(value)) {
      for (const child of value) if (isNode(child)) visit(source, child, edits, problems);
    } else if (isNode(value)) {
      visit(source, value, edits, problems);
    }
  }
};

/** Maps an emitted-code range back to the source it was copied from. */
type Segment = {
  readonly outputStart: number;
  readonly sourceStart: number;
  readonly length: number;
};

const sourceOffset = (segments: ReadonlyArray<Segment>, offset: number): number => {
  for (const segment of segments)
    if (offset < segment.outputStart + segment.length)
      return segment.sourceStart + (offset - segment.outputStart);

  const last = segments.at(-1);

  return last ? last.sourceStart + last.length : offset;
};

type CompiledEdits = {
  readonly code: string;
  readonly segments: ReadonlyArray<Segment>;
};

/** Apply edits in order, merging overlaps so a marker is removed once. */
const applyEdits = (source: string, edits: ReadonlyArray<Edit>): CompiledEdits => {
  const sorted = [...edits].sort((left, right) => left.start - right.start || left.end - right.end);
  const merged: Edit[] = [];

  for (const edit of sorted) {
    const last = merged.at(-1);

    if (last && edit.start <= last.end) last.end = Math.max(last.end, edit.end);
    else merged.push({ ...edit });
  }

  let code = "";
  let position = 0;
  const segments: Segment[] = [];

  for (const edit of merged) {
    const copied = source.slice(position, edit.start);

    if (copied) segments.push({ outputStart: code.length, sourceStart: position, length: copied.length });

    code += copied;
    position = Math.max(position, edit.end);
  }

  const tail = source.slice(position);

  if (tail) segments.push({ outputStart: code.length, sourceStart: position, length: tail.length });

  return { code: code + tail, segments };
};

/**
 * Transpile a TypeScript body, or explain why it cannot be stored. The error
 * is operator-facing: it names a line and column and never echoes source.
 */
export const compileScriptBody = (source: string): ScriptCompileResult => {
  let program: { body: Node[] };

  try {
    const parsed = parse(source, {
      sourceType: "module",
      plugins: ["typescript", "decorators-legacy", "decoratorAutoAccessors"],
      // Keep parentheses on the AST so erasing `(x) as T` cannot drop the
      // closing paren. Babel otherwise folds them into the inner expression.
      createParenthesizedExpressions: true,
      allowAwaitOutsideFunction: false,
      allowReturnOutsideFunction: false,
      errorRecovery: false,
      attachComment: false,
    });

    // SAFETY: Babel always returns a program here; the structural `Node` type
    // only covers the fields this module reads.
    // oxlint-disable-next-line quality/no-chained-type-assertions -- parser AST boundary
    program = parsed.program as unknown as { body: Node[] };
  } catch (error) {
    return { ok: false, problem: `TypeScript ${parseError(error)}` };
  }

  const edits: Edit[] = [];
  const problems: string[] = [];

  for (const statement of program.body) visit(source, statement, edits, problems);

  if (problems.length > 0) return { ok: false, problem: `TypeScript ${problems[0]}` };

  const { code, segments } = applyEdits(source, edits);

  // The device runtime evaluates a script, not a module. Parsing the result as
  // a script proves the emitted JavaScript is valid and also rejects top-level
  // await and anything TypeScript-only that slipped through.
  try {
    parse(code, { sourceType: "script", allowAwaitOutsideFunction: false });
  } catch (error) {
    const positioned = error as Error & { pos?: number };
    const mapped =
      typeof positioned.pos === "number" ? sourceOffset(segments, positioned.pos) : null;

    return {
      ok: false,
      problem:
        mapped === null
          ? `TypeScript ${parseError(error)} (the body uses syntax the script runtime cannot execute)`
          : `TypeScript ${locationOf(source, mapped)}: ${parseMessage(error)} (the body uses syntax the script runtime cannot execute)`,
    };
  }

  return { ok: true, code };
};

/**
 * Bump when the emitted JavaScript or supported surface changes. TypeScript
 * digests include it so a compiler fix re-delivers an install trigger.
 */
export const SCRIPT_COMPILER_VERSION = 1;

/** Whether a script language is compiled before delivery. */
export const SCRIPT_COMPILED_LANGUAGE = "typescript";

export const scriptLanguageNeedsCompilation = (language: string): boolean =>
  language === SCRIPT_COMPILED_LANGUAGE;
