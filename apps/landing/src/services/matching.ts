export type AccessKind = "subject" | "email" | "email_domain";

export interface PublishedAccess {
  readonly kind: AccessKind;
  readonly value: string;
  readonly permissions: readonly string[];
}

export interface MattraxAccount {
  readonly id: string;
  readonly email: string;
  readonly emailVerified: boolean;
}

export function foldAscii(value: string): string {
  return value.replaceAll(/[A-Z]+/g, (letters) => letters.toLowerCase());
}

export function accessValue(kind: AccessKind, value: string): string {
  return kind === "subject" ? value : foldAscii(value);
}

export function emailDomain(email: string): string | null {
  const at = email.lastIndexOf("@");
  return at < 0 ? null : foldAscii(email.slice(at + 1));
}

export interface AccountKeys {
  readonly subject: string;
  readonly email: string | null;
  readonly emailDomain: string | null;
}

export function accountKeys(account: MattraxAccount): AccountKeys {
  const email = account.emailVerified ? foldAscii(account.email) : null;
  return { subject: account.id, email, emailDomain: email === null ? null : emailDomain(email) };
}

export function accessMatches(entry: PublishedAccess, account: MattraxAccount): boolean {
  const keys = accountKeys(account);
  const value = accessValue(entry.kind, entry.value);
  switch (entry.kind) {
    case "subject":
      return value === keys.subject;
    case "email":
      return keys.email !== null && value === keys.email;
    case "email_domain":
      return keys.emailDomain !== null && value === keys.emailDomain;
  }
}

export function matchPermissions(entries: readonly PublishedAccess[], account: MattraxAccount): string[] {
  const permissions = new Set<string>();
  for (const entry of entries) {
    if (accessMatches(entry, account)) for (const permission of entry.permissions) permissions.add(permission);
  }
  return [...permissions].sort();
}
