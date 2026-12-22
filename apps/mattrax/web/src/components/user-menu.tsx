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
import { api } from "~/lib/api";
import type { Identity, ServicesMode } from "~/lib/api";
import { setShell } from "~/lib/shell";

function initials(name: string | undefined | null) {
  if (!name) return "?";
  const parts = name.trim().split(/\s+/);
  if (parts.length >= 2) return ((parts[0]?.[0] ?? "") + (parts[1]?.[0] ?? "")).toUpperCase();
  return parts[0]?.[0]?.toUpperCase() ?? "?";
}

export function displayName(identity: Identity) {
  return identity.name || identity.email || identity.subject;
}

export default function UserMenu(props: {
  identity: Identity;
  services: ServicesMode;
  variant?: "sidebar" | "bar";
  collapsed?: boolean;
}) {
  const navigate = useNavigate();
  const sidebar = () => props.variant !== "bar";

  const avatar = () => (
    <Avatar size="sm" class="size-6">
      <span aria-hidden="true">{initials(displayName(props.identity))}</span>
    </Avatar>
  );

  const signOut = async () => {
    await api.endSession();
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
        title={displayName(props.identity)}
      >
        <span class="sr-only">Account menu</span>
        <Show when={!props.collapsed || !sidebar()} fallback={avatar()}>
          <IdentityRow
            class="w-full"
            aria-hidden="true"
            media={avatar()}
            label={displayName(props.identity)}
            trailing={<ChevronsUpDown class="size-3.5 shrink-0" />}
          />
        </Show>
      </DropdownMenuTrigger>
      <DropdownMenuContent class="w-62">
        <DropdownMenuGroup>
          <div class="px-2 py-2">
            <IdentityRow
              media={avatar()}
              label={displayName(props.identity)}
              subtitle={props.identity.provider_name}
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
        <Show when={props.services !== "off"}>
          <DropdownMenuItem
            as="a"
            role="menuitem"
            href="https://mattrax.app/services"
            target="_blank"
            rel="noopener"
          >
            Mattrax Cloud Services
          </DropdownMenuItem>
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
