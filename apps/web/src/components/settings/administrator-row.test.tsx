// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { flush } from "solid-js";
import { AccountId } from "@mattrax/crypto";
import { afterEach, describe, expect, it } from "vitest";
import { recorder } from "../../../../../packages/config/testing/recorder.ts";
import type { TenantAccount } from "~/lib/enterprise";
import AdministratorRow from "./administrator-row";
import type { AdministratorRoleChoice } from "./administrator-row";

const account = (overrides: Partial<TenantAccount> = {}): TenantAccount =>
  ({
    accountId: "account-2",
    memberId: "member-2",
    name: "Ada Lovelace",
    email: "ada@example.test",
    role: "member",
    roleId: null,
    roleName: "Member",
    roleKind: "built-in",
    scopeTagIds: [],
    createdAt: "2026-01-01T00:00:00.000Z",
    ...overrides,
  }) as TenantAccount;

const roleChoices: ReadonlyArray<AdministratorRoleChoice> = [
  { value: "builtin:member", label: "Member", assignable: true, blockedReason: null },
  { value: "builtin:owner", label: "Owner", assignable: false, blockedReason: "Owner only" },
];

const cleanups: Array<() => void> = [];

const mount = (view: () => JSX.Element) => {
  const container = document.createElement("div");

  document.body.append(container);
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  cleanups.push(
    render(() => <QueryClientProvider client={client}>{view()}</QueryClientProvider>, container),
  );
  flush();

  return container;
};

const button = (container: HTMLElement, name: string) =>
  [...container.querySelectorAll("button")].find(
    (candidate) =>
      candidate.textContent?.trim() === name || candidate.getAttribute("aria-label") === name,
  );

afterEach(() => {
  for (const dispose of cleanups.splice(0).reverse()) dispose();
  document.body.replaceChildren();
});

const row = (props: Partial<Parameters<typeof AdministratorRow>[0]> = {}) => {
  const onTransferOwnership = recorder();

  const container = mount(() => (
    <AdministratorRow
      account={account()}
      tenantId="tenant-1"
      selfAccountId="account-1"
      selected={false}
      canWrite
      isOwner
      canChangeRole
      canManageScopeTags={false}
      canTransferOwnership
      roleChoices={roleChoices}
      roleValue="builtin:member"
      changeRolePending={false}
      removePending={false}
      onSelectedChange={() => undefined}
      onRoleChange={() => undefined}
      onRemove={() => undefined}
      onScopeTags={() => undefined}
      onTransferOwnership={onTransferOwnership}
      {...props}
    />
  ));

  return { container, onTransferOwnership };
};

describe("AdministratorRow", () => {
  it("keeps the checkbox and identity in one responsive group", () => {
    const { container } = row();
    const item = container.querySelector("li")!;
    const identity = item.querySelector("div.flex.min-w-0.flex-1")!;

    expect(item.className).toContain("sm:flex-row");
    expect(identity.className).toContain("items-start");
    expect(identity.className).toContain("sm:items-center");
    expect(identity.textContent).toContain("Ada Lovelace");
    expect(identity.textContent).toContain("ada@example.test");
  });

  it("shows Make owner only when the page says a transfer is available", () => {
    const { container, onTransferOwnership } = row();
    const makeOwner = button(container, "Make Ada Lovelace (ada@example.test) the owner")!;

    expect(makeOwner.textContent).toBe("Make owner");
    makeOwner.click();
    expect(onTransferOwnership).toHaveBeenCalledTimes(1);

    const hidden = row({ canTransferOwnership: false }).container;

    expect(button(hidden, "Make Ada Lovelace (ada@example.test) the owner")).toBeUndefined();
  });

  it("does not offer role controls on the signed-in administrator", () => {
    const selfAccountId = AccountId.fromParam("ac_account-1");

    const container = mount(() => (
      <AdministratorRow
        account={account({ accountId: selfAccountId, name: "Owner Account", role: "owner" })}
        tenantId="tenant-1"
        selfAccountId={selfAccountId}
        selected={false}
        canWrite
        isOwner
        canChangeRole={false}
        canManageScopeTags={false}
        canTransferOwnership={false}
        roleChoices={roleChoices}
        roleValue="builtin:owner"
        changeRolePending={false}
        removePending={false}
        onSelectedChange={() => undefined}
        onRoleChange={() => undefined}
        onRemove={() => undefined}
        onScopeTags={() => undefined}
        onTransferOwnership={() => undefined}
      />
    ));

    expect(container.querySelector("select")).toBeNull();
    expect(container.textContent).toContain("You");
  });

  it("locks the owner role for an actor without owner authority", () => {
    const { container } = row({
      account: account({ accountId: AccountId.fromParam("ac_owner-2"), role: "owner" }),
      canTransferOwnership: false,
      isOwner: false,
    });
    const select = container.querySelector("select")!;

    expect(select.disabled).toBe(true);
    expect(select.getAttribute("title")).toBe("Only a tenant owner can change the owner role");
  });
});
