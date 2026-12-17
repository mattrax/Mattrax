import { useSearchParams } from "@solidjs/router";
import { Button } from "@mattrax/ui";
import { onSettled } from "solid-js";
import ErrorScreen from "~/components/error-screen";
import { firstSearchValue } from "~/lib/auth-stub";

const ERRORS = {
  invalid_request: {
    title: "This sign-in request isn't valid",
    message:
      "The request is missing information, has expired, or has already been used. Return to sign in and try again.",
  },
  expired: {
    title: "This request has expired",
    message: "Sign-in and approval requests are short-lived. Start again to continue.",
  },
  session_expired: {
    title: "Your session has expired",
    message: "Sign in again to continue where you left off.",
  },
  signed_out: {
    title: "You've been signed out",
    message: "You have been signed out of this browser. Sign in again to continue.",
  },
  not_found: {
    title: "Page not found",
    message: "This page doesn't exist or was moved. Head back to sign in.",
  },
} as const;

type ErrorReason = keyof typeof ERRORS;

const isErrorReason = (value: string | undefined): value is ErrorReason =>
  value !== undefined && value in ERRORS;

export function ErrorPageContent(props: { reason: ErrorReason }) {
  const copy = () => ERRORS[props.reason];

  return (
    <ErrorScreen title={copy().title} message={copy().message}>
      <Button as="a" href="/login" size="lg" class="w-full">
        Back to sign in
      </Button>
    </ErrorScreen>
  );
}

export default function ErrorPage() {
  const [searchParams] = useSearchParams();
  const reason = () => {
    const value = firstSearchValue(searchParams.reason);
    return isErrorReason(value) ? value : "invalid_request";
  };

  onSettled(() => {
    document.title = "Sign-in error · Mattrax";
  });

  return <ErrorPageContent reason={reason()} />;
}

export function NotFoundPage() {
  onSettled(() => {
    document.title = "Page not found · Mattrax";
  });

  return <ErrorPageContent reason="not_found" />;
}
