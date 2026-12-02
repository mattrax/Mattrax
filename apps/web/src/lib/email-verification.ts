/**
 * Whether an account still needs Mattrax's own proof of its address.
 *
 * `emailVerified` alone is not enough: legacy rows and IdP-verified accounts
 * can both be true while lacking the `mattrax` provenance marker Self Service
 * needs for its email fallback.
 */
export const needsMattraxEmailVerification = (user: {
  readonly emailVerifiedBy?: "mattrax" | "idp" | null;
}): boolean => user.emailVerifiedBy !== "mattrax";
