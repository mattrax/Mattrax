import { LoadingState, Alert, TriangleAlert, Button } from "@mattrax/ui";
import { onSettled, createSignal, Show } from "solid-js";
import { AuthShell, ServicesHead } from "~/components/services";
import { RequireSession } from "~/components/services/shell";
import { bumpMemberships } from "~/services/auth-client";
import { errorMessage, finishLinkApproval } from "~/services/client";
import { ACCOUNT_PAGE_PATH } from "~/services/paths";

/** Stripe Checkout returns here after approving a self-hosted link. Finishes the approval and goes back to the server's callback. */
export default function LinkFinishPage() {
  const [failure, setFailure] = createSignal<string | null>(null);

  onSettled(() => {
    const approval = new URLSearchParams(window.location.search).get("approval");
    if (!approval) {
      setFailure("This page needs an approval from /services/link. Start again from your Mattrax server.");
      return;
    }
    void finishLinkApproval(approval)
      .then((result) => {
        bumpMemberships();
        window.location.assign(result.redirect);
      })
      .catch((error: unknown) => setFailure(errorMessage(error)));
  });

  return (
    <>
      <ServicesHead title="Finish linking" />
      <RequireSession>
        <AuthShell title="Finishing the link" description="Mattrax is confirming your subscription, then returns you to the server.">
          <Show
            when={!failure()}
            fallback={
              <div class="space-y-4">
                <Alert tone="destructive" icon={<TriangleAlert />} title="The link was not finished">
                  {failure()}
                </Alert>
                <Button as="a" href={ACCOUNT_PAGE_PATH} variant="outline" size="lg" class="h-10 w-full">
                  Go to your account
                </Button>
              </div>
            }
          >
            <div class="flex justify-center py-6">
              <LoadingState label="Finishing the link" />
            </div>
          </Show>
        </AuthShell>
      </RequireSession>
    </>
  );
}