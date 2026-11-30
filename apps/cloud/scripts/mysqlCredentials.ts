/**
 * Translate a MySQL `DATABASE_URL` into mysql2/drizzle credentials.
 *
 * MySQL URLs commonly carry `?ssl-mode=REQUIRED`, which mysql2 does not
 * understand and would silently ignore; translate it into the `ssl` object the
 * driver accepts. TLS policy is shared by the Drizzle config and operator CLIs
 * so a one-off command cannot accidentally connect without the deployment's
 * configured encryption.
 */

export type MySqlCredentials =
  | { readonly url: string }
  | {
      readonly host: string;
      readonly port: number;
      readonly user: string;
      readonly password: string;
      readonly database: string;
      readonly ssl: { readonly rejectUnauthorized: boolean };
    };

export const credentialsFromUrl = (value: string): MySqlCredentials => {
  const url = new URL(value);

  const sslMode =
    url.searchParams.get("ssl-mode") ??
    url.searchParams.get("ssl_mode") ??
    url.searchParams.get("ssl");

  if (!sslMode) {
    return { url: value };
  }

  url.searchParams.delete("ssl-mode");
  url.searchParams.delete("ssl_mode");
  url.searchParams.delete("ssl");

  return {
    host: url.hostname,
    port: url.port ? Number(url.port) : 3306,
    user: decodeURIComponent(url.username),
    password: decodeURIComponent(url.password),
    database: url.pathname.replace(/^\/+/, ""),
    ssl: {
      // MySQL's REQUIRED means "encrypt but do not verify the chain"; only the
      // VERIFY_* modes ask the driver to validate it.
      rejectUnauthorized: ["VERIFY_CA", "VERIFY_IDENTITY", "TRUE"].includes(sslMode.toUpperCase()),
    },
  };
};

/** Options accepted by `mysql2.createConnection` for either URL shape. */
export const mysqlConnectionOptionsFromUrl = (value: string) => {
  const credentials = credentialsFromUrl(value);

  return "url" in credentials ? { uri: credentials.url } : credentials;
};
