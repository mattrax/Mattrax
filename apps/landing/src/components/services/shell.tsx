import {
  Avatar,
  Breadcrumb,
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  LoadingState,
  Sheet,
  SheetContent,
  SheetTitle,
} from "@mattrax/ui";
import type { JSX } from "@solidjs/web";
import { useLocation } from "@solidjs/router";
import { createSignal, For, onSettled, Show } from "solid-js";
import { authClient, refreshSession, session } from "~/services/auth-client";
import { redirectToLogin } from "~/services/client";
import { ACCOUNT_PAGE_PATH, CLAIM_PAGE_PATH, LOGIN_PAGE_PATH } from "~/services/paths";

const initials = (name: string) =>
  name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0])
    .join("")
    .toUpperCase() || "?";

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

function SidebarContent(props: { onNavigate?: () => void }) {
  const location = useLocation();
  const items = () => [
    { href: "/services", label: "Tenants", current: location.pathname === "/services" || location.pathname.startsWith("/services/t/") },
    { href: CLAIM_PAGE_PATH, label: "Claim a server", current: location.pathname === CLAIM_PAGE_PATH },
  ];

  return (
    <div class="flex h-full flex-col gap-4 p-3">
      <a href="/services" class="px-2.5 py-1.5 text-sm font-semibold tracking-tight text-foreground" onClick={() => props.onNavigate?.()}>
        Mattrax Cloud Services
      </a>
      <nav aria-label="Services" class="flex flex-col gap-0.5">
        <For each={items()}>{(item) => <NavItem href={item.href} label={item.label} current={item.current} onNavigate={props.onNavigate} />}</For>
      </nav>
      <nav aria-label="Account" class="mt-auto flex flex-col gap-0.5 border-t border-border pt-3">
        <NavItem href={ACCOUNT_PAGE_PATH} label="Account" current={location.pathname === ACCOUNT_PAGE_PATH} onNavigate={props.onNavigate} />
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

export function ServicesShell(props: {
  page: string;
  parent?: { readonly label: string; readonly href: string };
  title: JSX.Element;
  description?: JSX.Element;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  const [menuOpen, setMenuOpen] = createSignal(false);
  const crumbs = () => [...(props.parent ? [props.parent] : []), { label: props.page }];

  return (
    <RequireSession>
      <div class="flex min-h-svh bg-background text-foreground">
        <aside class="sticky top-0 hidden h-svh w-60 shrink-0 border-r border-border bg-surface md:block">
          <SidebarContent />
        </aside>
        <div class="flex min-w-0 flex-1 flex-col">
          <header class="sticky top-0 z-10 flex h-14 items-center gap-3 border-b border-border bg-background/90 px-4 backdrop-blur sm:px-6">
            <Button variant="outline" size="sm" class="md:hidden" onClick={() => setMenuOpen(true)}>
              Menu
            </Button>
            <Sheet open={menuOpen()} onOpenChange={setMenuOpen}>
              <SheetContent side="left" class="w-72 p-0">
                <SheetTitle class="sr-only">Navigation</SheetTitle>
                <SidebarContent onNavigate={() => setMenuOpen(false)} />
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
