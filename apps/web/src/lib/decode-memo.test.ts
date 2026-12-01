import { describe, expect, it } from "vitest";
import { memoizeByReference } from "./decode-memo";

describe("memoizeByReference", () => {
  it("decodes once per input identity", () => {
    let decodes = 0;
    const payload = { value: 1 };
    const decode = memoizeByReference((input: { value: number }) => {
      decodes += 1;

      return { doubled: input.value * 2 };
    });

    const first = decode(payload);
    const second = decode(payload);

    expect(decodes).toBe(1);
    expect(second).toBe(first);
  });

  it("decodes again only when the response identity changes", () => {
    let decodes = 0;
    const decode = memoizeByReference((input: { value: number } | undefined) => {
      decodes += 1;

      return input ? input.value : null;
    });

    expect(decode(undefined)).toBeNull();
    expect(decode(undefined)).toBeNull();
    expect(decode({ value: 1 })).toBe(1);
    expect(decode({ value: 1 })).toBe(1);

    expect(decodes).toBe(3);
  });
});
