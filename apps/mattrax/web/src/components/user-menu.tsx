import { useNavigate } from "@solidjs/router";
import { Show } from "solid-js";
import {
  Avatar,
  cn,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  IdentityRow,
} from "@mattrax/ui";
import { BookOpen, ChevronsUpDown, LogOut, User } from "~/components/icons";
import { deleteSession } from "~/lib/api/api";
import { displayName, signInLabel } from "~/lib/session/identity";
import { setShell } from "~/lib/ui/shell";
import type { Shell } from "~/lib/ui/shell";

function initials(name: string | undefined | null) {
  if (!name) return "?";
  const parts = name.trim().split(/\s+/);
  if (parts.length >= 2) return ((parts[0]?.[0] ?? "") + (parts[1]?.[0] ?? "")).toUpperCase();
  return parts[0]?.[0]?.toUpperCase() ?? "?";
}

export default function UserMenu(props: {
  shell: Shell;
  variant?: "sidebar" | "bar";
  collapsed?: boolean;
}) {
  const navigate = useNavigate();
  const sidebar = () => props.variant !== "bar";

  const avatar = () => (
    <Avatar size="sm" class="size-6">
      <span aria-hidden="true">{initials(displayName(props.shell.session.actor))}</span>
    </Avatar>
  );

  const signOut = async () => {
    await deleteSession();
    setShell(null);
    navigate("/login", { replace: true });
  };

  return (
    <DropdownMenu placement={sidebar() ? "top-start" : "bottom-end"}>
      <DropdownMenuTrigger
        class={cn(
          sidebar()
            ? props.collapsed
              ? "mx-auto flex size-9 items-center justify-center rounded-md transition-colors hover:bg-hover"
              : "group flex h-10 w-full items-center rounded-md px-2 text-left transition-colors hover:bg-hover"
            : "flex size-7 items-center justify-center overflow-hidden",
        )}
        title={displayName(props.shell.session.actor)}
      >
        <span class="sr-only">Account menu</span>
        <Show when={!props.collapsed || !sidebar()} fallback={avatar()}>
          <IdentityRow
            class="w-full"
            aria-hidden="true"
            media={avatar()}
            label={displayName(props.shell.session.actor)}
            trailing={<ChevronsUpDown class="size-3.5 shrink-0" />}
          />
        </Show>
      </DropdownMenuTrigger>
      <DropdownMenuContent class="w-62">
        <DropdownMenuGroup>
          <div class="px-2 py-2">
            <IdentityRow
              media={avatar()}
              label={displayName(props.shell.session.actor)}
              subtitle={signInLabel(props.shell.session.actor, props.shell.mattrax)}
            />
          </div>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <DropdownMenuItem as="a" role="menuitem" href="/account">
          <User class="size-3.5" />
          Account
        </DropdownMenuItem>
        <DropdownMenuItem as="a" role="menuitem" href="/docs/" target="_self">
          <BookOpen class="size-3.5" />
          Docs
        </DropdownMenuItem>
        <Show when={props.shell.servicesUrl}>
          {(services) => (
            <DropdownMenuItem
              as="a"
              role="menuitem"
              href={`${services()}/services`}
              target="_blank"
              rel="noopener"
            >
              Mattrax Cloud Services
            </DropdownMenuItem>
          )}
        </Show>
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={() => void signOut()}>
          <LogOut class="size-3.5" />
          Sign out
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
