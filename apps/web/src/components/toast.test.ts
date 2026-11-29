// @vitest-environment happy-dom
import { describe, expect, it } from "vitest";
import { announcementText, copyToClipboard } from "./toast";

const clipboard = (writeText: (value: string) => Promise<void>) => {
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
};

describe("copyToClipboard", () => {
  it("reports success after a clipboard write", async () => {
    const writes: string[] = [];
    clipboard(async (value) => {
      writes.push(value);
    });

    await expect(copyToClipboard("hello", "Text")).resolves.toBe(true);
    expect(writes).toEqual(["hello"]);
    expect(announcementText()).toContain("Text copied");
  });

  it("reports a rejected clipboard write instead of failing silently", async () => {
    clipboard(async () => {
      throw new Error("denied");
    });

    await expect(copyToClipboard("hello", "Text")).resolves.toBe(false);
    expect(announcementText()).toContain("Could not copy to the clipboard");
    expect(announcementText()).toContain("Clipboard access was blocked");
  });
});
