# Mattrax web UI

The Solid 2 + Tailwind 4 client for the server's web UI. It contains the sign-in,
approval and enrollment screens, and a small dashboard: create a tenant, switch
between tenants, account settings and one overview per tenant. Devices,
deployments and the rest of a tenant are future work. They come once the design
settles.

## Routes

| Route | Page |
| --- | --- |
| `/` | Goes to your last tenant, else the first one you can open, else `/new`, else an empty state. |
| `/login` | Sign in to the server. |
| `/login/:tenant` | The tenant's sign-in options. |
| `/new` | Create a tenant. |
| `/t/:tenant` | Tenant overview: name, your permissions, link status, billing and warnings. |
| `/account` | Your identity, your permissions per tenant, theme, and sign out. |
| `/approvals/:id` | Approve a terminal or Android device sign-in. |
| `/enroll/:token` | Enroll a device through a tenant's enrollment URL. |
| `/error` | Error page. |

The dashboard shell (sidebar, tenant switcher, user menu, breadcrumb and theme)
is copied from the old `apps/web` dashboard.

## Development

Run the API server and the Vite dev server in two terminals:

```sh
cargo run -p mattrax -- serve
pnpm dev
```

Debug builds rebuild `apps/mattrax/web` automatically when its sources change
(set `MATTRAX_SKIP_WEB_BUILD=1` to skip this or build without `pnpm`), so
`mattrax serve` always has something current to serve.

The Vite dev server listens on <http://localhost:9050> and proxies API, auth and
protocol routes to `mattrax serve` (`http://127.0.0.1:9005` by default;
override with `MATTRAX_SERVER_URL`). Edit files under `src/` or
`packages/ui/src` and the browser updates through Vite's HMR WebSocket.

`mattrax serve` reads `apps/mattrax/web/dist` from disk in debug builds, so a
production build also refreshes what the server serves without recompiling.
Release builds embed the built `dist/` directory at compile time and fail if it
is missing; build the UI before compiling a release binary.

## Production build

```sh
pnpm build
```

The export goes to `apps/mattrax/web/dist` (`index.html`, hashed `assets/*`
and files from `public/`).