import { describe, expect, it } from "vitest";
import { decodeRuntimeBindings } from "./bindings.ts";

type StorageStub = {
  head: () => Promise<null>;
  get: () => Promise<null>;
  put: () => Promise<{ key: string }>;
  delete: () => Promise<void>;
  list: () => Promise<{ objects: []; truncated: boolean; delimitedPrefixes: [] }>;
};

const storage: StorageStub = {
  head: async () => null,
  get: async () => null,
  put: async () => ({ key: "probe" }),
  delete: async () => {},
  list: async () => ({ objects: [], truncated: false, delimitedPrefixes: [] }),
};

const base = {
  HYPERDRIVE: {
    host: "database.example.com",
    port: 3306,
    user: "mattrax",
    password: "secret",
    database: "mattrax",
  },
  STORAGE: storage,
  CF_VERSION_METADATA: { id: "selfhost" },
};

describe("self-host runtime bindings", () => {
  it("decodes the object bindings the shared runtime reads", () => {
    expect(decodeRuntimeBindings(base)).toMatchObject({
      HYPERDRIVE: { host: "database.example.com", port: 3306 },
      CF_VERSION_METADATA: { id: "selfhost" },
    });
  });

  it("accepts the empty MySQL user/password the shared database config allows", () => {
    expect(
      decodeRuntimeBindings({
        ...base,
        HYPERDRIVE: { ...base.HYPERDRIVE, user: "", password: "" },
      }),
    ).toMatchObject({ HYPERDRIVE: { user: "", password: "" } });
  });

  it("accepts an optional object email binding", () => {
    expect(
      decodeRuntimeBindings({ ...base, EMAIL: { send: async () => ({ messageId: "mail-1" }) } }),
    ).toHaveProperty("EMAIL.send");
  });

  it.each([
    ["missing storage", { ...base, STORAGE: undefined }],
    ["incomplete storage", { ...base, STORAGE: { head: async (): Promise<null> => null } }],
    ["missing hyperdrive", { ...base, HYPERDRIVE: undefined }],
    ["invalid database port", { ...base, HYPERDRIVE: { ...base.HYPERDRIVE, port: 0 } }],
    ["empty database host", { ...base, HYPERDRIVE: { ...base.HYPERDRIVE, host: "" } }],
    ["missing version metadata", { ...base, CF_VERSION_METADATA: undefined }],
    ["string email binding", { ...base, EMAIL: "not-an-object" }],
  ])("fails startup for %s", (_name, value) => {
    expect(() => decodeRuntimeBindings(value)).toThrow();
  });
});
