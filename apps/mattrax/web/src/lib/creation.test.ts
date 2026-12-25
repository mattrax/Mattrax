import { describe, expect, it } from "vite-plus/test";
import { readTenantGrant, servicesTenantUrl, servicesUrl, tenantGrantUrl } from "~/lib/creation";

const mattrax = (identity: string) => ({
  id: "mattrax",
  name: "Mattrax",
  protocol: "oidc" as const,
  identity,
});

describe("servicesUrl", () => {
  it("is the issuer of Mattrax SSO's identity", () => {
    expect(servicesUrl(mattrax("oidc:https://mattrax.app#https://mdm.example.com"))).toBe(
      "https://mattrax.app",
    );
    expect(servicesUrl(mattrax("oidc:http://localhost:5173#http://localhost:9000"))).toBe(
      "http://localhost:5173",
    );
  });

  it("is absent without Mattrax SSO or with an identity that isn't OIDC", () => {
    expect(servicesUrl(null)).toBeNull();
    expect(servicesUrl(mattrax("saml:https://idp.example.com"))).toBeNull();
  });
});

describe("servicesTenantUrl", () => {
  it("names the tenant by server key ID and tenant ID, as Cloud Services' tenant page reads them", () => {
    const url = new URL(
      servicesTenantUrl("https://mattrax.app", "sha256:ab/cd", "tnt_01J00000000000000000000000"),
    );
    const [, , , server, tenant] = url.pathname.split("/");
    expect(url.origin).toBe("https://mattrax.app");
    expect(decodeURIComponent(server ?? "")).toBe("sha256:ab/cd");
    expect(tenant).toBe("tnt_01J00000000000000000000000");
  });
});

describe("tenant grant round trip", () => {
  it("returns what Cloud Services puts in the fragment, for any name", () => {
    for (const name of ["Acme", "Acme & Co #1", "Ünïcødé = 100%", " spaced "]) {
      const fragment = [
        ["grant", "eyJ.a-b_c.d"],
        ["tenant_id", "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV"],
        ["name", name],
      ]
        .map(([key, value]) => `${key}=${encodeURIComponent(value ?? "")}`)
        .join("&");
      expect(readTenantGrant(`#${fragment}`)).toEqual({
        grant: "eyJ.a-b_c.d",
        tenantId: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV",
        name,
      });
    }
  });

  it("ignores a fragment without a grant", () => {
    expect(readTenantGrant("")).toBeNull();
    expect(readTenantGrant("#tenant_id=tnt_1&name=Acme")).toBeNull();
  });

  it("sends the server, tenant and name to the grant page", () => {
    const url = new URL(
      tenantGrantUrl({
        services: "https://mattrax.app",
        server: "https://mdm.example.com",
        tenantId: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV",
        name: "Acme & Co",
      }),
    );
    expect(url.origin + url.pathname).toBe("https://mattrax.app/services/tenant-grant");
    expect(Object.fromEntries(url.searchParams)).toEqual({
      server: "https://mdm.example.com",
      tenant_id: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV",
      name: "Acme & Co",
    });
  });
});
