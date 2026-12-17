import { Button } from "@mattrax/ui";
import { onSettled } from "solid-js";
import ErrorScreen from "./error-screen";

/** Last-resort screen when a route throws while rendering. */
export default function AppErrorFallback(props: { error: unknown; reset: () => void }) {
  onSettled(() => {
    console.error("Mattrax auth UI error", props.error);
  });

  return (
    <ErrorScreen
      title="Something went wrong"
      message="This page hit an unexpected error. Try again or reload the page."
    >
      <Button size="lg" class="w-full" onClick={() => props.reset()}>
        Try again
      </Button>
      <Button
        size="lg"
        variant="outline"
        class="w-full"
        onClick={() => {
          if (typeof location !== "undefined") location.reload();
        }}
      >
        Reload page
      </Button>
    </ErrorScreen>
  );
}
