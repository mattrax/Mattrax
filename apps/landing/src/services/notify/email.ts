import { Effect } from "effect";
import { MATTRAX_SENDER } from "../base/constants";
import { renderEmail } from "./email-layout";
import type { EmailContent } from "./email-layout";
import { Mailer } from "../platform/platform";
import type { Mail } from "../platform/platform";

export const sendWorkerEmail = Effect.fn("email.sendWorkerEmail")(function* (template: string, mail: Mail) {
  const mailer = yield* Mailer;
  const messageId = yield* mailer.send(mail);
  yield* Effect.logInfo("Sent an email", { template, outcome: messageId });
  return messageId;
});

export const sendMail = (to: string, content: EmailContent) =>
  Effect.gen(function* () {
    const mailer = yield* Mailer;
    const rendered = renderEmail(content);
    yield* mailer.send({ to, subject: rendered.subject, text: rendered.text, html: rendered.html, from: MATTRAX_SENDER });
  }).pipe(Effect.orDie);

export const sendSignInCodeEmail = (to: string, code: string) =>
  sendMail(to, {
    subject: "Your Mattrax sign-in code",
    preview: "Use this code to sign in to Mattrax.",
    heading: "Your sign-in code",
    intro: ["Use this code to sign in to Mattrax."],
    code,
    body: ["It expires in 5 minutes and works up to 3 times. If you did not try to sign in, you can ignore this email."],
    footer: ["Mattrax does not ask for this code by phone or chat."],
  });
