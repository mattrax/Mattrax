import { Show } from "solid-js";
import ErrorDetails from "~/components/error-details";
import { errorPresentation } from "~/lib/errors";
import { dismissGlobalError, globalError } from "~/lib/global-errors";
import { CircleAlert, X } from "~/components/ui/app-icons";
import { Button } from "@mattrax/ui";

/**
 * Last-resort display for mutation failures. Individual forms still render
 * inline errors; this ensures a missed `.error` never fails silently.
 */
export default function GlobalErrorBanner() {
  return (
    <Show when={globalError()}>
      {(notice) => {
        const presentation = () => errorPresentation(notice().error);

        return (
          <div class="pointer-events-none fixed inset-x-0 bottom-4 z-50 flex justify-center px-4">
            <div
              role="alert"
              aria-live="assertive"
              class="pointer-events-auto flex w-full max-w-lg items-start gap-2.5 rounded-xl border border-destructive/30 bg-card p-3.5 text-foreground shadow-popover"
            >
              <CircleAlert class="mt-0.5 size-4 shrink-0" />
              <div class="min-w-0 flex-1">
                <p class="text-xs font-medium">{presentation().title}</p>
                <p class="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                  {presentation().message}
                </p>
                <ErrorDetails
                  error={notice().error}
                  class="mt-1 space-y-0.5 text-xs leading-relaxed text-muted-foreground"
                />
              </div>
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label="Dismiss error"
                onClick={dismissGlobalError}
              >
                <X class="size-3.5" />
              </Button>
            </div>
          </div>
        );
      }}
    </Show>
  );
}
