import { Email } from "@yielded/auth/Schema";
import { Schema } from "effect";

/**
 * The registration claim sent to `beginPasskeyRegistration`.
 *
 * Registration cannot provision an account without the mailbox proof, so the
 * wire shape requires `grant`. It lives outside `auth.ts` because the browser
 * needs the contract while the rest of the auth module imports the server-only
 * strategy stack; `@yielded/auth/Schema` is the small, browser-safe subpath
 * that carries the branded email codec.
 */
export const Registration = Schema.Struct({
  name: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(120)),
  email: Schema.String.check(Schema.isMaxLength(320)).pipe(Schema.decodeTo(Email)),
  /**
   * Proof that the address completed the guest verification code. The created
   * subject starts verified only when it matches a live challenge. Registration
   * cannot provision an account without this mailbox proof.
   */
  grant: Schema.NonEmptyString.check(Schema.isMaxLength(128)),
});

export type Registration = typeof Registration.Type;

/** The JSON the browser sends; `email` is a plain string before decoding. */
export type RegistrationPayload = typeof Registration.Encoded;
