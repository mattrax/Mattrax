import { Alert, Badge, Button, cn, SheetDescription, SheetHeader, SheetTitle } from "@mattrax/ui";
import { createSignal, For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import CopyValue from "~/components/ui/copy-value";
import type { AuditEvent } from "~/lib/api/api";
import type { Field } from "~/lib/audit/audit";
import {
  absoluteTime,
  actorFields,
  assertNever,
  filterActions,
  kindFamily,
  originFields,
  outcomeView,
} from "~/lib/audit/audit";
import type { DetailBlock } from "~/lib/audit/audit-details";
import { describeEvent } from "~/lib/audit/audit-details";
import { copyToClipboard } from "~/lib/ui/clipboard";

const OUTCOME_DOT = { success: "success", failure: "destructive", denied: "warning" } as const;

function Section(props: { title: string; children: JSX.Element }) {
  return (
    <section class="space-y-2">
      <h3 class="text-xs font-medium text-muted-foreground">{props.title}</h3>
      {props.children}
    </section>
  );
}

function FieldList(props: { fields: Field[] }) {
  return (
    <dl class="grid gap-3 text-sm sm:grid-cols-2">
      <For each={props.fields}>
        {(item) => (
          <div class={cn(item.value.length > 36 && "sm:col-span-2")}>
            <dt class="text-xs text-muted-foreground">{item.label}</dt>
            <dd class={cn("break-all", item.mono && "font-mono text-xs")}>{item.value}</dd>
          </div>
        )}
      </For>
    </dl>
  );
}

function renderBlock(block: DetailBlock): JSX.Element {
  switch (block.type) {
    case "fields":
      return (
        <div class="space-y-2">
          <Show when={block.title}>
            {(title) => <h3 class="text-xs font-medium text-muted-foreground">{title()}</h3>}
          </Show>
          <FieldList fields={block.fields} />
        </div>
      );
    case "list":
      return (
        <Section title={block.title}>
          <Show
            when={block.items.length > 0}
            fallback={<p class="text-sm text-muted-foreground">{block.empty}</p>}
          >
            <ul class="space-y-2">
              <For each={block.items}>
                {(item) => (
                  <li class="rounded-md border border-border p-2.5 text-xs">
                    <p class="font-mono font-medium text-foreground break-all">{item.primary}</p>
                    <For each={item.secondary}>
                      {(line) => <p class="mt-0.5 break-words text-muted-foreground">{line}</p>}
                    </For>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </Section>
      );
    case "note":
      return <p class="text-sm text-muted-foreground">{block.text}</p>;
    default:
      return assertNever(block);
  }
}

export default function AuditDetail(props: {
  event: AuditEvent;
  onFilter: (term: string) => void;
}) {
  const [copied, setCopied] = createSignal<"idle" | "copied" | "failed">("idle");
  const family = () => kindFamily(props.event.kind);
  const outcome = () => outcomeView(props.event.outcome);
  const blocks = () => describeEvent(props.event);
  const filters = () => filterActions(props.event);

  const copyJson = async () => {
    const ok = await copyToClipboard(JSON.stringify(props.event, null, 2));
    setCopied(ok ? "copied" : "failed");
  };

  return (
    <>
      <SheetHeader>
        <div class="flex flex-wrap items-center gap-2">
          <Badge variant={family().variant}>{family().label}</Badge>
          <Badge variant={outcome().variant} dot={OUTCOME_DOT[outcome().tone]}>
            {outcome().label}
          </Badge>
        </div>
        <SheetTitle class="break-words">{props.event.summary}</SheetTitle>
        <SheetDescription>
          <time datetime={props.event.at}>{absoluteTime(props.event.at)}</time>
          {" · "}
          <span class="font-mono">{props.event.kind}</span>
        </SheetDescription>
      </SheetHeader>

      <Show when={outcome().detail}>
        {(detail) => (
          <Alert tone={outcome().tone === "failure" ? "destructive" : "warning"}>{detail()}</Alert>
        )}
      </Show>

      <Section title="Actor">
        <FieldList fields={actorFields(props.event.actor)} />
      </Section>

      <Show
        when={props.event.origin}
        fallback={
          <p class="text-sm text-muted-foreground">No client request recorded for this event.</p>
        }
      >
        {(origin) => (
          <Section title="Origin">
            <FieldList fields={originFields(origin())} />
          </Section>
        )}
      </Show>

      <div class="space-y-4">
        <For each={blocks()}>{(block) => renderBlock(block)}</For>
      </div>

      <Section title="Actions">
        <div class="flex flex-wrap gap-2">
          <For each={filters()}>
            {(action) => (
              <Button
                type="button"
                variant="outline"
                size="xs"
                onClick={() => props.onFilter(action.term)}
              >
                Only {action.label}
              </Button>
            )}
          </For>
          <Button type="button" variant="outline" size="xs" onClick={() => void copyJson()}>
            Copy JSON
          </Button>
        </div>
        <Show when={copied() !== "idle"}>
          <p role="status" class="text-xs text-muted-foreground">
            {copied() === "copied" ? "JSON copied" : "Couldn't copy. Select the JSON instead."}
          </p>
        </Show>
        <p class="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
          Event ID <CopyValue value={props.event.id} label="event ID" />
        </p>
      </Section>
    </>
  );
}
