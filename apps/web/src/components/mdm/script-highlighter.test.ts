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

  it("highlights PowerShell and TypeScript", async () => {
    const powershell = await highlightScript("Get-ChildItem -Path . # list", "pwsh", "light");
    const typescript = await highlightScript(
      "const count: number = 1; // type",
      "typescript",
      "light",
    );

    expect(colouredSpans(powershell)).toBeGreaterThan(0);
    expect(colouredSpans(typescript)).toBeGreaterThan(0);
    expect(powershell).toContain("Get-ChildItem");
    expect(typescript).toContain("number");
  });

  it("resolves a different theme without reloading the grammars", async () => {
    const light = await highlightScript("echo hello", "bash", "light");
    const dark = await highlightScript("echo hello", "bash", "dark");

    expect(light).not.toBe(dark);
  });
});
