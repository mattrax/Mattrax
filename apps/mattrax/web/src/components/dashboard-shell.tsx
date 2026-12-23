import { useNavigate } from "@solidjs/router";
import type { JSX } from "@solidjs/web";
import { createSignal, onSettled, Show } from "solid-js";
import {
  Button,
  cn,
  LoadingState,
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@mattrax/ui";
import BrandLogo from "~/components/brand-logo";
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbLink,
  BreadcrumbList,
  BreadcrumbPage,
  BreadcrumbSeparator,
} from "~/components/ui/breadcrumb";
import { LayoutDashboard, Menu, PanelLeftClose, PanelLeftOpen } from "~/components/icons";
import { ErrorText, errorMessage } from "~/components/layout";
import TenantSwitcher from "~/components/tenant-switcher";
import UserMenu from "~/components/user-menu";
import { loadShell, shell as shellState } from "~/lib/shell";
import { dashboardTenants } from "~/lib/tenants";

const SIDEBAR_COLLAPSED_KEY = "mattrax:sidebar-collapsed";

function readCollapsed(): boolean {
  if (typeof localStorage === "undefined") return false;
  return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === "true";
}

export default function DashboardShell(props: {
  /** The tenant this page belongs to, when the page is scoped to one. */
  tenantId?: string;
  /** The current page's name for the breadcrumb. */
  page: string;
  children: JSX.Element;
}) {
  const navigate = useNavigate();
  const [collapsed, setCollapsed] = createSignal(readCollapsed());
  const [mobileOpen, setMobileOpen] = createSignal(false);
  const [loadError, setLoadError] = createSignal<unknown>(null);

  onSettled(() => {
    void loadShell()
      .then((next) => {
        if (!next) navigate("/login", { replace: true });
      })
      .catch((error: unknown) => setLoadError(error));
  });

  const toggleSidebar = () => {
    const next = !collapsed();
    setCollapsed(next);
    localStorage.setItem(SIDEBAR_COLLAPSED_KEY, String(next));
  };

  const tenants = () => dashboardTenants(shellState()?.tenants ?? []);
  const active = () => shellState()?.tenants.find((tenant) => tenant.id === props.tenantId);

  const sidebar = (sidebarProps: { collapsed: boolean; onNavigate?: () => void }) => {
    const state = shellState();
    return (
      <div class="flex h-full min-h-0 flex-col bg-shell">
        <div class="flex h-14 shrink-0 items-center justify-center px-4">
          <a
            href="/"
            class="flex items-center rounded-md outline-none transition-opacity duration-150 hover:opacity-80 focus-visible:ring-2 focus-visible:ring-ring/60"
            aria-label="Mattrax home"
            onClick={() => sidebarProps.onNavigate?.()}
          >
            <Show when={!sidebarProps.collapsed} fallback={<BrandLogo mark class="text-lg" />}>
              <BrandLogo class="h-3" />
            </Show>
          </a>
        </div>
        <Show when={state}>
          {(current) => (
            <div class="px-2.5 pb-2">
              <TenantSwitcher
                active={active()}
                tenants={tenants()}
                canCreate={current().session.can_create_tenants}
                collapsed={sidebarProps.collapsed}
                onNavigate={sidebarProps.onNavigate}
              />
            </div>
          )}
        </Show>
        <nav aria-label="Primary" class="min-h-0 flex-1 overflow-y-auto px-2.5 pb-4">
          <Show when={props.tenantId}>
            {(id) => (
              <a
                href={`/t/${id()}`}
                class={cn(
                  "flex h-8 items-center gap-2 rounded-md px-2 text-xs font-medium text-muted-foreground transition-colors hover:bg-hover hover:text-foreground",
                  sidebarProps.collapsed && "mx-auto size-8 justify-center px-0",
                )}
                aria-current={props.page === "Overview" ? "page" : undefined}
                title="Overview"
                onClick={() => sidebarProps.onNavigate?.()}
              >
                <LayoutDashboard class="size-3.5" />
                <Show when={!sidebarProps.collapsed}>Overview</Show>
              </a>
            )}
          </Show>
        </nav>
        <Show when={state}>
          {(current) => (
            <div class="border-t border-border/60 px-2.5 py-2">
              <UserMenu
                identity={current().session}
                services={current().services}
                collapsed={sidebarProps.collapsed}
              />
            </div>
          )}
        </Show>
      </div>
    );
  };

  return (
    <div class="flex min-h-svh bg-page text-foreground">
      <aside
        class={cn(
          "sticky top-0 hidden h-svh shrink-0 border-r border-border transition-[width] duration-150 lg:flex",
          collapsed() ? "w-14" : "w-60",
        )}
      >
        {sidebar({ collapsed: collapsed() })}
      </aside>

      <div class="flex min-w-0 flex-1 flex-col">
        <header class="relative z-40 shrink-0 border-b border-border bg-shell/95 backdrop-blur">
          <div class="flex h-12 items-center gap-2 px-3 sm:px-5">
            <Button
              variant="ghost"
              size="icon-sm"
              class="lg:hidden"
              aria-label="Open navigation"
              onClick={() => setMobileOpen(true)}
            >
              <Menu class="size-4" />
            </Button>
            <Button
              variant="ghost"
              size="icon-sm"
              class="hidden lg:inline-flex"
              aria-label={collapsed() ? "Expand sidebar" : "Collapse sidebar"}
              aria-pressed={collapsed() ? "true" : "false"}
              title={collapsed() ? "Expand sidebar" : "Collapse sidebar"}
              onClick={toggleSidebar}
            >
              <Show when={collapsed()} fallback={<PanelLeftClose class="size-4" />}>
                <PanelLeftOpen class="size-4" />
              </Show>
            </Button>
            <span class="mx-1 hidden h-3.5 w-px bg-border lg:block" aria-hidden="true" />
            <div class="min-w-0 flex-1">
              <Breadcrumb>
                <BreadcrumbList>
                  <Show when={active()}>
                    {(tenant) => (
                      <>
                        <BreadcrumbItem class="hidden sm:inline-flex">
                          <BreadcrumbLink href={`/t/${tenant().id}`} class="max-w-32">
                            {tenant().name}
                          </BreadcrumbLink>
                        </BreadcrumbItem>
                        <BreadcrumbSeparator class="hidden sm:flex" />
                      </>
                    )}
                  </Show>
                  <BreadcrumbItem class="min-w-0">
                    <BreadcrumbPage>{props.page}</BreadcrumbPage>
                  </BreadcrumbItem>
                </BreadcrumbList>
              </Breadcrumb>
            </div>
            <Show when={shellState()}>
              {(current) => (
                <span class="lg:hidden">
                  <UserMenu
                    identity={current().session}
                    services={current().services}
                    variant="bar"
                  />
                </span>
              )}
            </Show>
          </div>
        </header>

        <main
          id="main"
          tabindex="-1"
          class="flex min-h-0 w-full flex-1 flex-col overflow-y-auto focus:outline-none"
        >
          <Show
            when={!loadError()}
            fallback={
              <div class="p-6">
                <ErrorText error={loadError()} />
                <p class="mt-2 text-xs text-muted-foreground">{errorMessage(loadError())}</p>
              </div>
            }
          >
            <Show
              when={shellState() !== undefined}
              fallback={
                <div class="p-6">
                  <LoadingState label="Loading" />
                </div>
              }
            >
              <Show when={shellState()}>{props.children}</Show>
            </Show>
          </Show>
        </main>
      </div>

      <Sheet open={mobileOpen()} onOpenChange={setMobileOpen}>
        <SheetContent side="left" class="left-0 right-auto w-66 max-w-66">
          <SheetHeader class="sr-only">
            <SheetTitle>Navigation</SheetTitle>
            <SheetDescription>Tenants and account</SheetDescription>
          </SheetHeader>
          {sidebar({ collapsed: false, onNavigate: () => setMobileOpen(false) })}
        </SheetContent>
      </Sheet>
    </div>
  );
}
