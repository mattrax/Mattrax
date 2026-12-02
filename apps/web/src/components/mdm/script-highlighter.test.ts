import { describe, expect, it } from "vitest";
import { highlightScript } from "./script-highlighter";

const colouredSpans = (html: string) => html.match(/<span style="color:[^"]+">/g)?.length ?? 0;

describe("script highlighter", () => {
  it("highlights the Unix shells with the shell grammar", async () => {
    for (const language of ["bash", "zsh", "sh"] as const) {
      const html = await highlightScript('echo "$HOME" # shell', language, "dark");

      expect(html).toContain("$HOME");
      expect(html).not.toContain("<pre");
      expect(colouredSpans(html)).toBeGreaterThan(0);
    }
  });

  it("highlights PowerShell", async () => {
    const powershell = await highlightScript("Get-ChildItem -Path . # list", "pwsh", "light");

    expect(colouredSpans(powershell)).toBeGreaterThan(0);
    expect(powershell).toContain("Get-ChildItem");
  });

  it("highlights TypeScript", async () => {
    const html = await highlightScript(
      'interface Report { ok: boolean }\nconst report: Report = { ok: true };',
      "typescript",
      "dark",
    );

    expect(colouredSpans(html)).toBeGreaterThan(0);
    expect(html).toContain("interface");
    expect(html).toContain("boolean");
  });

  it("resolves a different theme without reloading the grammars", async () => {
    const light = await highlightScript("echo hello", "bash", "light");
    const dark = await highlightScript("echo hello", "bash", "dark");

    expect(light).not.toBe(dark);
  });
});
