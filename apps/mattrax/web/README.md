# Mattrax auth web UI

The Solid 2 + Tailwind 4 client for the hosted sign-in screens. This app only
contains the auth UI; the dashboard remains separate.

## Development

Run the API server and the Vite dev server in two terminals:

```sh
cargo run -p mattrax -- serve
pnpm dev
```

Debug builds rebuild `apps/mattrax/web` automatically when its sources change
(set `MATTRAX_SKIP_WEB_BUILD=1` to skip this or build without `pnpm`), so
`mattrax serve` always has something current to serve.

The Vite dev server listens on <http://localhost:9050> and proxies API, OAuth
and protocol routes to `mattrax serve` (`http://127.0.0.1:9005` by default;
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
