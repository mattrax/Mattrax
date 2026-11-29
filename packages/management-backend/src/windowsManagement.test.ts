import { describe, expect, it } from "vitest";
import { Option, Schema } from "effect";
import { WindowsManagementRequest } from "./index.js";

const base = {
  sessionID: "1",
  msgID: "2",
  source: "device-1",
  target: "https://mdm.example.com",
  statuses: [],
  alerts: [],
};

const entry = {
  cmdID: "2",
  msgRef: "1",
  cmdRef: "3",
  cmd: "Get",
  data: "200",
  items: [
    {
      source: { locURI: "./DevDetail/SwV" },
      target: { locURI: "./DevDetail/SwV" },
      meta: { format: "chr", type: "text/plain" },
      data: "10.0.19045.3803",
    },
  ],
};

const decode = Schema.decodeUnknownSync(WindowsManagementRequest);
const decodeOption = Schema.decodeUnknownOption(WindowsManagementRequest);

describe("WindowsManagementRequest", () => {
  it("decodes valid Status, Alert and Results entries", () => {
    const decoded = decode({
      ...base,
      statuses: [entry],
      alerts: [{ cmdID: "3", data: "1226" }],
      results: [entry],
    });

    expect(decoded.statuses).toEqual([entry]);
    expect(decoded.alerts).toEqual([{ cmdID: "3", data: "1226" }]);
    expect(decoded.results).toEqual([entry]);
  });

  it("rejects a Status entry without a CmdID", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          statuses: [{ cmdRef: "3", data: "200" }],
        }),
      ),
    ).toBe(true);
  });

  it("rejects non-string CmdRef and Data values", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          statuses: [{ cmdID: "2", cmdRef: 3, data: 200 }],
        }),
      ),
    ).toBe(true);
  });

  it("rejects an Item whose target has no LocURI", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          alerts: [{ cmdID: "3", items: [{ target: {} }] }],
        }),
      ),
    ).toBe(true);
  });

  it("rejects a non-array Status block", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          statuses: { cmdID: "2" },
        }),
      ),
    ).toBe(true);
  });

  it("rejects malformed Results entries the inventory parser used to ignore", () => {
    for (const results of [
      [null],
      ["not-a-result"],
      [{ cmdID: "5", cmdRef: 2 }],
      [{ cmdID: "5", items: [{ source: { locURI: "./DevDetail/SwV" }, data: 12345 }] }],
    ]) {
      expect(
        Option.isNone(
          decodeOption({
            ...base,
            results,
          }),
        ),
      ).toBe(true);
    }
  });
});
