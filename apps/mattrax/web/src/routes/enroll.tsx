import { Button } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { useParams, useSearchParams } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText } from "~/components/layout";
import QrCode from "~/components/qr-code";
import CopyValue from "~/components/ui/copy-value";
import {
  deleteSession,
  getAuthProviders,
  getSession,
  getTenantEnrollment,
  isStatus,
  signInForm,
} from "~/lib/api/api";
import type { SessionInfo, SignInProvidersResponse, TenantEnrollment } from "~/lib/api/api";
import { firstSearchValue } from "~/lib/ui/auth";

export default function EnrollPage() {
  const params = useParams<{ tenant: string }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const [page, setPage] = createSignal<SignInProvidersResponse | null | undefined>(undefined);
  const [session, setSession] = createSignal<SessionInfo | null | undefined>(undefined);
  const [options, setOptions] = createSignal<TenantEnrollment | undefined>(undefined);
  const [denied, setDenied] = createSignal(false);
  const [loadError, setLoadError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);
  const platform = () => firstSearchValue(searchParams.platform);
  const tenantName = () => page()?.tenant?.name;
  const enrollmentUrl = () => `${window.location.origin}/enroll/${params.tenant}`;
  const returnTo = () => {
    const query = new URLSearchParams();
    const current = platform();
    if (current) query.set("platform", current);
    const text = query.toString();
    return text ? `/enroll/${params.tenant}?${text}` : `/enroll/${params.tenant}`;
  };
  const appLink = () => {
    const query = new URLSearchParams({ v: "2", url: enrollmentUrl() });
    const pin = options()?.android_key_pin;
    if (pin) query.set("key", pin);
    return `mattrax://enroll?${query}`;
  };

  const loadOptions = () =>
    getTenantEnrollment({ path: { tenant: params.tenant } }).then(setOptions, (error: unknown) => {
      if (isStatus(error, 403)) setDenied(true);
      else setLoadError(error);
    });

  onSettled(() => {
    document.title = "Enroll a device · Mattrax";
    getAuthProviders({ query: { tenant: params.tenant } }).then(setPage, (error: unknown) => {
      if (isStatus(error, 404)) setPage(null);
      else setLoadError(error);
    });
    getSession().then(
      (current) => {
        setSession(current);
        return loadOptions();
      },
      () => setSession(null),
    );
  });

  const signOut = async () => {
    setBusy(true);
    try {
      await deleteSession();
      setSession(null);
      setDenied(false);
    } catch (error) {
      setLoadError(error);
    } finally {
      setBusy(false);
    }
  };

  return (
    <AuthCard
      title={tenantName() ? `Enroll a device in ${tenantName()}` : "Enroll a device"}
      branding={page()?.tenant}
    >
      <ErrorText error={loadError()} />
      <Show
        when={page() !== null}
        fallback={
          <p class="text-center text-sm text-muted-foreground">
            This enrollment link isn't valid. Ask your administrator for a new one.
          </p>
        }
      >
        <Show
          when={page()}
          fallback={
            <Show when={!loadError()}>
              <p class="text-center text-sm text-muted-foreground">Loading…</p>
            </Show>
          }
        >
          {(current) => (
            <Show
              when={session() !== undefined}
              fallback={<p class="text-center text-sm text-muted-foreground">Loading…</p>}
            >
              <Show
                when={session()}
                fallback={
                  <div class="space-y-3">
                    <p class="text-sm text-muted-foreground">
                      Sign in to enroll a device in this organisation.
                    </p>
                    <For each={current().providers}>
                      {(provider) => (
                        <Button
                          size="lg"
                          class="w-full"
                          onClick={() =>
                            signInForm({
                              provider: provider.id,
                              tenant: params.tenant,
                              return_to: returnTo(),
                            })
                          }
                        >
                          Sign in with {provider.name}
                        </Button>
                      )}
                    </For>
                  </div>
                }
              >
                {(identity) => (
                  <Show
                    when={!denied()}
                    fallback={
                      <div class="space-y-4 text-center">
                        <p class="text-sm text-muted-foreground">
                          You can't enroll devices in this tenant. Ask your administrator for access.
                        </p>
                        <p class="text-sm text-muted-foreground">
                          Signed in as{" "}
                          <strong class="text-foreground">
                            {identity().actor.email ?? identity().actor.subject}
                          </strong>
                          .
                        </p>
                        <Button
                          size="lg"
                          variant="outline"
                          class="w-full"
                          disabled={busy()}
                          onClick={() => void signOut()}
                        >
                          Sign out
                        </Button>
                      </div>
                    }
                  >
                    <Show
                      when={options()}
                      fallback={
                        <Show when={!loadError()}>
                          <p class="text-center text-sm text-muted-foreground">Loading…</p>
                        </Show>
                      }
                    >
                      {(current) => (
                        <div class="space-y-5">
                          <Show
                            when={platform()}
                            fallback={
                              <div class="space-y-3">
                                <p class="text-sm text-muted-foreground">
                                  Choose the platform of the device you are enrolling.
                                </p>
                                <Show when={current().apple}>
                                  <Button
                                    size="lg"
                                    class="w-full"
                                    onClick={() => setSearchParams({ platform: "apple" })}
                                  >
                                    Apple (iPhone, iPad, Mac)
                                  </Button>
                                </Show>
                                <Show when={current().android}>
                                  <Button
                                    size="lg"
                                    class="w-full"
                                    variant="outline"
                                    onClick={() => setSearchParams({ platform: "android" })}
                                  >
                                    Android
                                  </Button>
                                </Show>
                              </div>
                            }
                          >
                            {(choice) => (
                              <Show
                                when={choice() === "apple" && current().apple}
                                fallback={
                                  <Show
                                    when={choice() === "android" && current().android}
                                    fallback={
                                      <p class="text-sm text-muted-foreground">
                                        This platform isn't enabled for this tenant.
                                      </p>
                                    }
                                  >
                                    <div class="space-y-4">
                                      <p class="text-sm text-muted-foreground">
                                        Install the Mattrax app on the device, then scan this code with
                                        its camera or open the link on the device. You confirm the
                                        enrollment in the browser when the app asks.
                                      </p>
                                      <div class="flex justify-center rounded-md bg-white p-3">
                                        <QrCode value={appLink()} size={176} />
                                      </div>
                                      <Button as="a" size="lg" class="w-full" href={appLink()}>
                                        Open in the Mattrax app
                                      </Button>
                                      <div class="flex justify-center">
                                        <CopyValue value={enrollmentUrl()} label="enrollment URL" />
                                      </div>
                                      <Button
                                        size="lg"
                                        variant="outline"
                                        class="w-full"
                                        onClick={() => setSearchParams({ platform: undefined })}
                                      >
                                        Back
                                      </Button>
                                    </div>
                                  </Show>
                                }
                              >
                                <div class="space-y-4">
                                  <p class="text-sm text-muted-foreground">
                                    Signed in as{" "}
                                    <strong class="text-foreground">
                                      {identity().actor.email ?? identity().actor.subject}
                                    </strong>
                                    .
                                  </p>
                                  <Button
                                    as="a"
                                    size="lg"
                                    class="w-full"
                                    href={`/enroll/${params.tenant}/apple/profile`}
                                  >
                                    Download profile
                                  </Button>
                                  <p class="text-xs leading-5 text-muted-foreground">
                                    Enrolling a device several people share? If you manage this
                                    tenant's devices,{" "}
                                    <a
                                      class="underline underline-offset-2"
                                      href={`/enroll/${params.tenant}/apple/profile?user=shared`}
                                    >
                                      download a shared-device profile
                                    </a>{" "}
                                    instead.
                                  </p>
                                </div>
                              </Show>
                            )}
                          </Show>
                        </div>
                      )}
                    </Show>
                  </Show>
                )}
              </Show>
            </Show>
          )}
        </Show>
      </Show>
    </AuthCard>
  );
}
