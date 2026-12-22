import {
  Avatar,
  Breadcrumb,
  Button,
  ChevronsUpDown,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  Field,
  Input,
  Label,
  LoadingState,
  Plus,
  Sheet,
  SheetContent,
  SheetTitle,
} from "@mattrax/ui";
import type { JSX } from "@solidjs/web";
import { useLocation, useNavigate } from "@solidjs/router";
import { createSignal, For, onSettled, Show } from "solid-js";
import { authClient, authError, bumpMemberships, errorText, refreshSession, session } from "~/services/auth-client";
import { redirectToLogin } from "~/services/client";
import type { Membership } from "~/services/client";
import {
  ACCOUNT_PAGE_PATH,
  billingPagePath,
  LOGIN_PAGE_PATH,
  membersPagePath,
  orgPagePath,
  settingsPagePath,
} from "~/services/paths";
import { createMemberships, membershipFor } from "~/lib/memberships";

const initials = (name: string) =>
  name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0])
    .join("")
    .toUpperCase() || "?";

const slugFor = (name: string) => {
  const base =
    name
      .toLowerCase()
      .normalize("NFKD")
      .replaceAll(/[^a-z0-9]+/g, "-")
      .replaceAll(/^-+|-+$/g, "")
      .slice(0, 40) || "organisation";
  const suffix = Array.from(crypto.getRandomValues(new Uint8Array(3)), (byte) => byte.toString(16).padStart(2, "0")).join("");
  return `${base}-${suffix}`;
};

/** Gates a signed-in page: checks the session on mount and sends signed-out visitors to sign-in. */
export function RequireSession(props: { children: JSX.Element }) {
  onSettled(() => {
    void refreshSession().then((state) => {
      if (state.status === "signedOut") redirectToLogin();
    });
  });

  return (
    <Show
      when={session().status === "signedIn"}
      fallback={
        <div class="flex min-h-svh items-center justify-center bg-background">
          <LoadingState label="Checking your session" />
        </div>
      }
    >
      {props.children}
    </Show>
  );
}

function CreateOrganisationDialog(props: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const navigate = useNavigate();
  const [name, setName] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const value = name().trim();
    if (!value) {
      setError("Enter a name for the organisation.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const created = await authClient.organization.create({ name: value, slug: slugFor(value) });
      if (created.error || !created.data) throw authError(created.error ?? {});
      await authClient.organization.setActive({ organizationId: created.data.id });
      await refreshSession();
      bumpMemberships();
      setName("");
      props.onOpenChange(false);
      navigate(orgPagePath(created.data.id));
    } catch (error_) {
      setError(errorText(error_, "We could not create the organisation. Try again."));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent class="max-w-sm">
        <form onSubmit={(event) => void submit(event)} novalidate class="space-y-4">
          <DialogHeader>
            <DialogTitle>Create an organisation</DialogTitle>
            <DialogDescription>Organisations own linked servers and their billing. You can invite people later.</DialogDescription>
          </DialogHeader>
          <Field>
            <Label for="organisation-name">Name</Label>
            <Input
              id="organisation-name"
              autofocus
              required
              value={name()}
              aria-invalid={error() ? "true" : undefined}
              onInput={(event) => {
                setName(event.currentTarget.value);
                setError(null);
              }}
            />
          </Field>
          <Show when={error()}>
            {(message) => (
              <p role="alert" class="text-sm text-destructive">
                {message()}
              </p>
            )}
          </Show>
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy()} onClick={() => props.onOpenChange(false)}>
              Cancel
            </Button>
            <Button type="submit" pending={busy()}>
              Create organisation
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function OrganisationSwitcher(props: { org: string | undefined; memberships: readonly Membership[] | undefined; onNavigate?: () => void }) {
  const navigate = useNavigate();
  const [creating, setCreating] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const activeId = () => {
    const state = session();
    return state.status === "signedIn" ? state.activeOrganizationId : null;
  };
  const shown = () =>
    membershipFor(props.memberships, props.org) ??
    props.memberships?.find((membership) => membership.organization.id === activeId()) ??
    props.memberships?.[0];

  const switchTo = async (membership: Membership) => {
    setError(null);
    const { error: failure } = await authClient.organization.setActive({ organizationId: membership.organization.id });
    if (failure) {
      setError(errorText(failure, "Could not switch organisation. Try again."));
      return;
    }
    await refreshSession();
    props.onNavigate?.();
    navigate(orgPagePath(membership.organization.id));
  };

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger class="flex w-full items-center gap-2.5 rounded-lg border border-border bg-card p-2 text-left shadow-card hover:bg-hover">
          <Show when={shown()} fallback={<span class="h-8 flex-1 text-sm text-muted-foreground">Loading organisations</span>}>
            {(current) => (
              <>
                <Avatar size="sm">{initials(current().organization.name)}</Avatar>
                <span class="min-w-0 flex-1">
                  <span class="block truncate text-sm font-medium text-foreground">{current().organization.name}</span>
                  <span class="block text-xs capitalize text-muted-foreground">{current().role}</span>
                </span>
              </>
            )}
          </Show>
          <ChevronsUpDown class="size-4 shrink-0 text-subtle-foreground" />
        </DropdownMenuTrigger>
        <DropdownMenuContent class="w-64">
          <DropdownMenuLabel>Organisations</DropdownMenuLabel>
          <For each={props.memberships ?? []}>
            {(membership) => (
              <DropdownMenuItem onSelect={() => void switchTo(membership)}>
                <Avatar size="sm">{initials(membership.organization.name)}</Avatar>
                <span class="min-w-0 flex-1 truncate">{membership.organization.name}</span>
                <span class="text-xs capitalize text-muted-foreground">{membership.role}</span>
              </DropdownMenuItem>
            )}
          </For>
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={() => {
              setCreating(true);
            }}>
            <Plus />
            Create organisation
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <Show when={error()}>
        {(message) => (
          <p role="alert" class="px-1 text-xs text-destructive">
            {message()}
          </p>
        )}
      </Show>
      <CreateOrganisationDialog open={creating()} onOpenChange={setCreating} />
    </>
  );
}

function NavItem(props: { href: string; label: string; current: boolean; onNavigate?: () => void }) {
  return (
    <a
      href={props.href}
      aria-current={props.current ? "page" : undefined}
      onClick={() => props.onNavigate?.()}
      class={
        props.current
          ? "rounded-md bg-active px-2.5 py-1.5 text-sm font-medium text-foreground"
          : "rounded-md px-2.5 py-1.5 text-sm text-muted-foreground hover:bg-hover hover:text-foreground"
      }
    >
      {props.label}
    </a>
  );
}

function SidebarContent(props: { org: string | undefined; memberships: readonly Membership[] | undefined; onNavigate?: () => void }) {
  const location = useLocation();
  const orgNav = (org: string) => [
    {
      href: orgPagePath(org),
      label: "Servers",
      current: location.pathname === orgPagePath(org) || location.pathname.startsWith(`${orgPagePath(org)}/servers/`),
    },
    { href: membersPagePath(org), label: "Members", current: location.pathname === membersPagePath(org) },
    { href: billingPagePath(org), label: "Billing", current: location.pathname === billingPagePath(org) },
    { href: settingsPagePath(org), label: "Settings", current: location.pathname === settingsPagePath(org) },
  ];

  return (
    <div class="flex h-full flex-col gap-4 p-3">
      <OrganisationSwitcher org={props.org} memberships={props.memberships} onNavigate={props.onNavigate} />
      <nav aria-label="Organisation" class="flex flex-col gap-0.5">
        <Show when={props.org}>
          {(org) => (
            <For each={orgNav(org())}>
              {(item) => <NavItem href={item.href} label={item.label} current={item.current} onNavigate={props.onNavigate} />}
            </For>
          )}
        </Show>
      </nav>
      <nav aria-label="Account" class="mt-auto flex flex-col gap-0.5 border-t border-border pt-3">
        <NavItem
          href={ACCOUNT_PAGE_PATH}
          label="Account"
          current={location.pathname === ACCOUNT_PAGE_PATH}
          onNavigate={props.onNavigate}
        />
      </nav>
    </div>
  );
}

function UserMenu() {
  const user = () => {
    const state = session();
    return state.status === "signedIn" ? state.user : null;
  };
  const signOut = async () => {
    await authClient.signOut();
    window.location.replace(LOGIN_PAGE_PATH);
  };

  return (
    <DropdownMenu>
      <DropdownMenuTrigger aria-label="Account menu" class="flex items-center rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring">
        <Avatar size="sm">{initials(user()?.name || user()?.email || "?")}</Avatar>
      </DropdownMenuTrigger>
      <DropdownMenuContent class="w-56">
        <DropdownMenuLabel>
          <span class="block truncate text-sm font-medium text-foreground">{user()?.name}</span>
          <span class="block truncate text-xs text-muted-foreground">{user()?.email}</span>
        </DropdownMenuLabel>
        <DropdownMenuSeparator />
        <DropdownMenuItem as="a" href={ACCOUNT_PAGE_PATH}>
          Account
        </DropdownMenuItem>
        <DropdownMenuItem as="a" href="/docs" target="_blank" rel="noreferrer">
          Docs
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={() => void signOut()}>Sign out</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * The signed-in app shell: organisation switcher and navigation in a sidebar
 * (a sheet on small screens), breadcrumbs and the user menu in the header, and
 * the page heading above the content.
 */
export function ServicesShell(props: {
  org?: string;
  page: string;
  title: JSX.Element;
  description?: JSX.Element;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  const memberships = createMemberships();
  const [menuOpen, setMenuOpen] = createSignal(false);
  const organisationName = () => membershipFor(memberships.data(), props.org)?.organization.name;
  const crumbs = () => {
    const items: { label: string; href?: string }[] = [];
    if (props.org) items.push({ label: organisationName() ?? "Organisation", href: orgPagePath(props.org) });
    items.push({ label: props.page });
    return items;
  };

  return (
    <RequireSession>
      <div class="flex min-h-svh bg-background text-foreground">
        <aside class="sticky top-0 hidden h-svh w-60 shrink-0 border-r border-border bg-surface md:block">
          <SidebarContent org={props.org} memberships={memberships.data()} />
        </aside>
        <div class="flex min-w-0 flex-1 flex-col">
          <header class="sticky top-0 z-10 flex h-14 items-center gap-3 border-b border-border bg-background/90 px-4 backdrop-blur sm:px-6">
            <Button variant="outline" size="sm" class="md:hidden" onClick={() => setMenuOpen(true)}>
              Menu
            </Button>
            <Sheet open={menuOpen()} onOpenChange={setMenuOpen}>
              <SheetContent side="left" class="w-72 p-0">
                <SheetTitle class="sr-only">Navigation</SheetTitle>
                <SidebarContent org={props.org} memberships={memberships.data()} onNavigate={() => setMenuOpen(false)} />
              </SheetContent>
            </Sheet>
            <div class="min-w-0 flex-1 truncate">
              <Breadcrumb items={crumbs()} />
            </div>
            <UserMenu />
          </header>
          <main class="flex-1 px-4 py-8 sm:px-8">
            <div class="page-enter mx-auto w-full max-w-3xl">
              <header class="mb-8 flex flex-wrap items-end justify-between gap-4">
                <div class="min-w-0">
                  <h1 class="text-2xl font-semibold tracking-tight">{props.title}</h1>
                  <Show when={props.description}>
                    <div class="mt-1.5 text-sm text-subtle-foreground">{props.description}</div>
                  </Show>
                </div>
                <Show when={props.actions}>
                  <div class="flex shrink-0 items-center gap-2">{props.actions}</div>
                </Show>
              </header>
              <div class="space-y-6">{props.children}</div>
            </div>
          </main>
        </div>
      </div>
    </RequireSession>
  );
}