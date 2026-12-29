import { Button, Input } from "@mattrax/ui";
import { createMemo, createUniqueId, For, Show } from "solid-js";
import type { AuditQueryIssue } from "~/lib/api/api";
import { AUDIT_EXAMPLES, issueParts } from "~/lib/audit/audit";

function IssueCaret(props: { query: string; issue: AuditQueryIssue }) {
  const parts = createMemo(() => issueParts(props.query, props.issue));
  return (
    <pre
      aria-hidden="true"
      class="overflow-x-auto font-mono text-xs leading-5 whitespace-pre text-foreground"
    >
      {parts().before}
      <mark class="rounded-sm bg-destructive/15 text-destructive">{parts().bad}</mark>
      {parts().after}
      {"\n"}
      {" ".repeat(parts().column)}
      <span class="text-destructive">{"^".repeat(parts().width)}</span>
    </pre>
  );
}

export default function AuditQueryBox(props: {
  value: string;
  applied: string;
  issue?: AuditQueryIssue;
  fix?: string;
  onInput: (value: string) => void;
  onSubmit: () => void;
  onExample: (query: string) => void;
  onFix: () => void;
}) {
  const inputId = createUniqueId();
  const errorId = createUniqueId();

  return (
    <div class="space-y-3">
      <form
        role="search"
        class="space-y-2"
        onSubmit={(event) => {
          event.preventDefault();
          props.onSubmit();
        }}
      >
        <div class="flex gap-2">
          <label for={inputId} class="sr-only">
            Filter audit events
          </label>
          <Input
            id={inputId}
            name="q"
            type="text"
            class="h-8 min-w-0 flex-1 font-mono text-xs"
            value={props.value}
            placeholder="kind:device.* outcome:failure after:-24h"
            autocomplete="off"
            autocapitalize="none"
            spellcheck={false}
            aria-invalid={props.issue ? "true" : undefined}
            aria-describedby={props.issue ? errorId : undefined}
            onInput={(event) => props.onInput(event.currentTarget.value)}
          />
          <Button type="submit" variant="outline" size="sm">
            Search
          </Button>
        </div>
        <div class="flex flex-wrap items-center gap-1.5">
          <span class="text-xs text-muted-foreground">Examples</span>
          <For each={AUDIT_EXAMPLES}>
            {(example) => (
              <Button
                type="button"
                variant="outline"
                size="xs"
                class="font-normal"
                title={example.query}
                onClick={() => props.onExample(example.query)}
              >
                {example.label}
              </Button>
            )}
          </For>
        </div>
      </form>

      <Show when={props.issue}>
        {(issue) => (
          <div class="space-y-2 rounded-lg border border-destructive/25 bg-destructive/[0.06] p-3">
            <IssueCaret query={props.applied} issue={issue()} />
            <p id={errorId} class="text-xs text-destructive">
              {issue().message}
            </p>
            <Show when={props.fix}>
              {(fix) => (
                <Button type="button" variant="outline" size="xs" onClick={() => props.onFix()}>
                  Use <span class="font-mono">{fix()}</span>
                </Button>
              )}
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}
