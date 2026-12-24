import type { Effect } from "effect";
import { sendSignInCodeEmail } from "./email";
import type { AppServices } from "./runtime";

export const sendSignInCode = (email: string, code: string) => sendSignInCodeEmail(email, code) satisfies Effect.Effect<void, never, AppServices>;
