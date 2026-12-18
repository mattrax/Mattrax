export { firstSearchValue, looksLikeEmail } from "./auth";
export const STUB_AUTH = {
  maxAttempts: 5,
  resendCooldownSeconds: 30,
  sendNotice: "A verification code is on its way.",
  resendNotice: "A new verification code has been sent.",
} as const;
