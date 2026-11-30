/**
 * HTTP request-target parsing at the Node boundary.
 *
 * Node passes the raw request target through. Only origin-form targets
 * (`/path?query`) are accepted: absolute-form, authority-form, asterisk-form
 * and scheme-relative targets are not valid for this host. Parsing is also the
 * first place a malformed target can throw, so the caller must turn a `null`
 * result into a 400 rather than letting an exception reach the process.
 */
export const pathnameFromRequestTarget = (
  target: string | undefined,
  origin: URL,
): string | null => {
  if (
    target === undefined ||
    target.length === 0 ||
    !target.startsWith("/") ||
    target.startsWith("//") ||
    target.includes("#") ||
    target.includes("\\")
  )
    return null;

  try {
    const url = new URL(target, origin);

    // A single-slash target cannot change the authority, but keep the check as
    // a guard if this function is reused with a broader target policy.
    return url.origin === origin.origin ? url.pathname : null;
  } catch {
    return null;
  }
};
