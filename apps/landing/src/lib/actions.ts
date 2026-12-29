import { createSignal } from "solid-js";
import { errorText } from "~/services/auth/auth-client";

/** One action at a time: which one is busy, and the message when it fails. */
export function createAction() {
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  const run = async (label: string, action: () => Promise<void>) => {
    if (busy()) return;
    setBusy(label);
    setError(null);
    try {
      await action();
    } catch (error_) {
      setError(errorText(error_));
    } finally {
      setBusy(null);
    }
  };

  return { busy, error, run, setError };
}
