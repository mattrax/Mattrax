import type { Effect } from "effect";
import { sendSignInCodeEmail } from "../notify/email";
import type { AppServices } from "../tenancy/runtime";

export const sendSignInCode = (email: string, code: string) => sendSignInCodeEmail(email, code) satisfies Effect.Effect<void, never, AppServices>;
