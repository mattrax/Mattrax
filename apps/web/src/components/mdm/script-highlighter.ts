import { createHighlighterCore } from "@shikijs/core";
import type { HighlighterCore } from "@shikijs/core";
import { createJavaScriptRegexEngine } from "@shikijs/engine-javascript";
import powershell from "@shikijs/langs/powershell";
import shellscript from "@shikijs/langs/shellscript";
import typescript from "@shikijs/langs/typescript";
import githubDark from "@shikijs/themes/github-dark-default";
import githubLight from "@shikijs/themes/github-light-default";
import type { ScriptLanguage } from "~/lib/script-editor-options";

/**
 * The script body highlighter. This module is imported lazily by the editor,
 * so the grammars and the TextMate engine never reach the scripts list or the
 * initial dashboard bundle. The shell grammar covers bash, zsh and sh, the
 * PowerShell grammar covers pwsh, and the TypeScript grammar covers the
 * compiled script language.
 */
export type ScriptHighlightLanguage = ScriptLanguage;

export type ScriptHighlightTheme = "light" | "dark";

const THEMES = {
  light: "github-light-default",
  dark: "github-dark-default",
} as const;

const languageFor = (language: ScriptHighlightLanguage) =>
  language === "pwsh" ? "powershell" : language === "typescript" ? "typescript" : "shellscript";

let highlighter: Promise<HighlighterCore> | undefined;

const loadHighlighter = () =>
  (highlighter ??= createHighlighterCore({
    themes: [githubLight, githubDark],
    // The shell grammar declares bash, sh, shell and zsh as aliases, so one
    // grammar highlights every Unix shell the script service accepts.
    langs: [shellscript, powershell, typescript],
    engine: createJavaScriptRegexEngine({ forgiving: true }),
  }));

/**
 * Highlight a script into inline token spans for the editor overlay.
 *
 * `structure: "inline"` omits Shiki's own `<pre>`: the editor supplies the
 * box, typography and scroll position, and the output is only coloured spans.
 * Shiki escapes the source text before it reaches this HTML string.
 */
export async function highlightScript(
  code: string,
  language: ScriptHighlightLanguage,
  theme: ScriptHighlightTheme,
): Promise<string> {
  const instance = await loadHighlighter();

  return instance.codeToHtml(code, {
    lang: languageFor(language),
    theme: THEMES[theme],
    structure: "inline",
  });
}
