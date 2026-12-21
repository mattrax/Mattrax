import {
  Alert,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  CircleCheck,
  Field,
  Input,
  Label,
  TriangleAlert,
} from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import { createSignal, onSettled, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";
import { VENDOR_CERTIFICATE_PATH, VENDOR_CSR_PATH } from "~/services/paths";

function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

/**
 * Where the operator renews the Apple MDM vendor certificate, from the link in
 * the daily renewal email. The upload token is in the URL fragment so it never
 * reaches the server until the upload. Rendered on demand, never prerendered.
 */
export default function ServicesVendorPage() {
  const [token, setToken] = createSignal<string | null>(null);
  const [file, setFile] = createSignal<File | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [expiresAt, setExpiresAt] = createSignal<number | null>(null);

  onSettled(() => {
    const value = new URLSearchParams(window.location.hash.slice(1)).get("token");
    setToken(value || null);
    // Keep the token out of the address bar, history and screenshots.
    if (value) history.replaceState(null, "", window.location.pathname);
  });

  const upload = async () => {
    const selected = file();
    if (!selected) return;
    setBusy(true);
    setError(null);
    try {
      const response = await fetch(VENDOR_CERTIFICATE_PATH, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ token: token(), certificate: toBase64(new Uint8Array(await selected.arrayBuffer())) }),
      });
      const data = (await response.json().catch(() => null)) as { message?: string; not_after?: number } | null;
      if (!response.ok) throw new Error(data?.message ?? "Upload failed. Try again.");
      setExpiresAt(data?.not_after ?? null);
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Upload failed. Try again.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <Title>Renew the MDM vendor certificate — Mattrax</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />

      <SurfaceEdges />
      <div class="shell page-enter flex justify-center py-14 sm:py-20">
        <div class="w-full max-w-md space-y-4 text-foreground">
          <div class="mb-8 text-center">
            <h1 class="text-2xl font-semibold">MDM vendor certificate</h1>
            <p class="mt-1 text-sm text-subtle-foreground">
              Renew the Apple MDM vendor certificate that Mattrax Services signs push certificate requests with.
            </p>
          </div>

          <Show when={expiresAt()}>
            {(notAfter) => (
              <Alert tone="success" icon={<CircleCheck />} title="The new certificate is live">
                It expires on {new Date(notAfter() * 1000).toISOString().slice(0, 10)}. You can close this page.
              </Alert>
            )}
          </Show>

          <Show when={!expiresAt()}>
            <Card>
              <CardHeader>
                <CardTitle>1. Download the CSR</CardTitle>
                <CardDescription>
                  Upload it in the Apple Developer portal under Certificates, MDM CSR, then download the certificate
                  Apple returns.
                </CardDescription>
              </CardHeader>
              <CardContent>
                <Button as="a" href={VENDOR_CSR_PATH} variant="outline" class="w-full" download>
                  Download CSR
                </Button>
              </CardContent>
            </Card>

            <Card>
              <CardHeader>
                <CardTitle>2. Upload the certificate</CardTitle>
                <CardDescription>The .cer file from Apple. It goes live as soon as it passes the checks.</CardDescription>
              </CardHeader>
              <CardContent class="space-y-4">
                <Show
                  when={token()}
                  fallback={
                    <Alert tone="destructive" icon={<TriangleAlert />} title="No upload link">
                      Open this page from the link in the latest renewal email.
                    </Alert>
                  }
                >
                  <Field>
                    <Label for="certificate">Certificate</Label>
                    <Input
                      id="certificate"
                      type="file"
                      accept=".cer,.crt,.pem,application/pkix-cert"
                      onChange={(event) => setFile(event.currentTarget.files?.[0] ?? null)}
                    />
                  </Field>
                  <Button type="button" class="w-full" pending={busy()} disabled={!file() || busy()} onClick={() => void upload()}>
                    Upload certificate
                  </Button>
                </Show>
                <Show when={error()}>
                  {(message) => (
                    <p role="alert" class="page-enter text-center text-sm text-destructive">
                      {message()}
                    </p>
                  )}
                </Show>
              </CardContent>
            </Card>
          </Show>
        </div>
      </div>
    </>
  );
}