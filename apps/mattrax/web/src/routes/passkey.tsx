import { useNavigate, useSearchParams } from "@solidjs/router";
import { Button } from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import { firstSearchValue, loadSession, safeNext } from "~/lib/auth";
import { passkeyRegister } from "~/lib/webauthn";

export default function PasskeyPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const next = () => safeNext(firstSearchValue(searchParams.next), "/");
  const [message, setMessage] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);

  onSettled(() => {
    document.title = "Add a passkey · Mattrax";
    void loadSession()
      .then((info) => {
        if (!info.account) navigate("/login", { replace: true });
      })
      .catch(() => navigate("/login", { replace: true }));
  });

  const register = async () => {
    setBusy(true);
    setError(null);
    try {
      await passkeyRegister();
      setMessage("Passkey added.");
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Could not add a passkey.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <AppShell title="Add a passkey" subtitle="Sign in faster next time with a passkey on this device.">
      <div class="space-y-4">
        <Show when={message()}>
          <p role="status" class="text-center text-sm text-success">{message()}</p>
        </Show>
        <Show when={error()}>
          <p role="alert" class="text-center text-sm text-destructive">{error()}</p>
        </Show>
        <Button size="lg" class="w-full" disabled={busy()} onClick={() => void register()}>
          Add a passkey
        </Button>
        <Button size="lg" variant="outline" class="w-full" onClick={() => navigate(next(), { replace: true })}>
          Skip for now
        </Button>
      </div>
    </AppShell>
  );
}