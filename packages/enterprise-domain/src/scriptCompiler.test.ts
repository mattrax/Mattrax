import { describe, expect, it } from "vitest";
import { compileScriptBody, scriptLanguageNeedsCompilation } from "./scriptCompiler.ts";

const compiled = (source: string): string => {
  const result = compileScriptBody(source);

  if (!result.ok) throw new Error(result.problem);

  return result.code;
};

const problem = (source: string): string => {
  const result = compileScriptBody(source);

  if (result.ok) throw new Error(`expected a compile error, got:\n${result.code}`);

  return result.problem;
};

describe("TypeScript script compiler", () => {
  it("erases annotations, interfaces and type aliases", () => {
    const code = compiled(`
      interface Device { name: string; groups?: string[] }
      type Summary = { count: number };

      const device: Device = { name: "Mac", groups: ["all"] };
      const summary: Summary = { count: device.groups?.length ?? 0 };

      function describe(value: Device, suffix?: string): string {
        const label: string = value.name + (suffix ?? "");
        return label;
      }

      console.log(describe(device), summary.count);
    `);

    expect(code).not.toMatch(/interface|type Summary|: Device|: Summary|: string|\?:/);
    expect(code).toContain("const device =");
    expect(code).toContain("function describe(value, suffix)");
    expect(code).toContain("const label =");
  });

  it("erases generics, as, satisfies, non-null assertions and type arguments", () => {
    const code = compiled(`
      const values = new Map<string, number>();
      const first = values.get("a")!;
      const config = { retries: 3 } as const;
      const checked = config satisfies Record<string, number>;

      function identity<T extends object>(value: T): T {
        return value;
      }

      const picked = identity<{ retries: number }>(config);
      const list: Array<string> = ["a", "b"];
      console.log(first, checked.retries, picked.retries, list.join(","));
    `);

    expect(code).not.toMatch(/string, number|as const|satisfies|<T|<\{ retries|Array</);
    expect(code).toContain("new Map()");
    expect(code).toContain('values.get("a")');
    expect(code).toContain("function identity(value)");
    expect(code).toContain("identity(config)");
    expect(code).toContain('const list = ["a", "b"]');
  });

  it("erases class member types and implements clauses", () => {
    const code = compiled(`
      interface Marker { mark(): string }

      class Report implements Marker {
        readonly name: string;
        private count?: number;

        constructor(name: string) {
          this.name = name;
        }

        mark(): string {
          return this.name + String(this.count ?? 0);
        }
      }

      console.log(new Report("A").mark());
    `);

    expect(code).not.toMatch(/implements|readonly|private|: string|: number|\?:/);
    expect(code).toContain("class Report {");
    expect(code).toContain("constructor(name)");
    expect(code).toContain("mark()");
  });

  it("keeps parentheses around an asserted expression", () => {
    expect(compiled("const a = (x) as number;")).toContain("const a = (x);");
    expect(compiled("const a = ((x)) as number;")).toContain("const a = ((x));");
    expect(compiled("f((x) as number, y);")).toContain("f((x), y);");
    expect(compiled("const a = (x /* note */) as number;")).toContain("(x /* note */);");
    expect(compiled("const a = (x) as number + 1;")).toContain("(x) + 1;");
    expect(compiled("const a = <number>(x);")).toContain("const a = (x);");
  });

  it("keeps the separator after a static modifier", () => {
    const code = compiled("class C { static readonly x: number = 1; static y = 2; }");

    expect(code).toContain("static x = 1");
    expect(code).toContain("static y = 2");
    expect(code).not.toContain("staticx");
  });

  it("removes optional markers that have no type annotation", () => {
    expect(compiled("function f(a?) { return a }")).toContain("function f(a)");
  });

  it("keeps ordinary JavaScript untouched apart from whitespace", () => {
    const source = "const value = 1;\nconsole.log(value + 1);\n";

    expect(compiled(source)).toBe(source);
  });

  it("reports a syntax error with a line and column", () => {
    const message = problem("const answer: number = ;");

    expect(message).toContain("TypeScript line 1");
    expect(message).toMatch(/column/);
  });

  it("rejects module syntax because a script is a single file", () => {
    expect(problem('import fs from "node:fs";')).toMatch(/cannot import or export/);
    expect(problem("export const value = 1;")).toMatch(/cannot import or export/);
  });

  it("rejects TypeScript constructs with runtime semantics", () => {
    expect(problem("enum Mode { On, Off }")).toMatch(/enums are not supported/);
    expect(problem("namespace Helpers { export const x = 1 }")).toMatch(/namespaces/);
    expect(problem("class A { constructor(private x: number) {} }")).toMatch(
      /parameter properties/,
    );
    expect(problem("@sealed class A {}")).toMatch(/decorators/);
    expect(problem("class A { accessor value: number = 1 }")).toMatch(/accessor fields/);
  });

  it("rejects top-level await and explicit this parameters", () => {
    expect(problem("await Promise.resolve(1);")).toMatch(/await/);
    expect(problem("function f(this: Window) {}")).toMatch(/this/);
  });

  it("only compiles the typescript language", () => {
    expect(scriptLanguageNeedsCompilation("typescript")).toBe(true);
    expect(scriptLanguageNeedsCompilation("bash")).toBe(false);
    expect(scriptLanguageNeedsCompilation("pwsh")).toBe(false);
  });
});
