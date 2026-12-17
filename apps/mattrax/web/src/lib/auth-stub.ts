/** Static stand-ins until Part B wires the auth endpoints. */

export const STUB_AUTH = {
  maxAttempts: 5,
  resendCooldownSeconds: 30,
  sendNotice: "A verification code is on its way.",
  resendNotice: "A new verification code has been sent.",
} as const;

export const looksLikeEmail = (value: string) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim());

export function firstSearchValue(value: unknown): string | undefined {
  if (Array.isArray(value)) return typeof value[0] === "string" ? value[0] : undefined;
  return typeof value === "string" ? value : undefined;
}
