# Mattrax landing page

The marketing landing page for Mattrax. It is a Solid Start v2 app (SolidJS 2,
Vite Plus, Tailwind CSS v4) that is statically prerendered and deployed as a
Cloudflare Worker with static assets via `@cloudflare/vite-plugin`.

## Commands

Run from the repository root:

```sh
pnpm install
pnpm --filter @mattrax/landing dev      # http://localhost:9060
pnpm --filter @mattrax/landing build    # prerenders into dist/client + dist/server
pnpm --filter @mattrax/landing typecheck
pnpm --filter @mattrax/landing preview
```

To deploy (uses the `cf` CLI's login; run `cf auth login` once):

```sh
pnpm --filter @mattrax/landing build
pnpm --filter @mattrax/landing exec cf deploy --prebuilt --dry-run   # validate
pnpm --filter @mattrax/landing exec cf deploy --prebuilt             # deploy
```

`pnpm --filter @mattrax/landing deploy` (`cf deploy`) builds and deploys in one step.

The Worker (`mattrax`) and its custom domain (`mattrax.app`) are
configured in `cloudflare.config.ts`. The build prerenders every route into
static HTML, so Cloudflare serves pages from its edge cache without invoking
the Worker. The Worker script runs only for the PostHog reverse proxy
(`/ph_4DkU/*`) and requests that do not match an asset. `vite build` writes
the Build Output to `.cloudflare/output`.

`public/_headers` configures long-lived immutable caching for the hashed
`/assets/*` build output and shorter cache lifetimes for public images, while
HTML stays revalidated so a deployment takes effect immediately. Static assets
(logo, icons, manifest, OG image, 404 page) are in `public/`.

## Analytics

PostHog web analytics, web vitals and error tracking initialize in the browser
from `src/lib/analytics.ts` using a hardcoded public write-only project token.
Requests go through the Worker's `/ph_4DkU/*` reverse proxy
(`src/middleware.ts`), which forwards static/array traffic to
`us-assets.i.posthog.com` and ingestion traffic to `us.i.posthog.com`. The
Vite dev server proxies the same path.

## Links

Every destination used on the landing page lives in `src/lib/links.ts`
(`GET_STARTED_URL`, `GITHUB_URL`, `DISCORD_URL`, `AUTHOR_URL`, plus the
`SECURITY_URL`, `PRIVACY_URL` and `TERMS_URL` routes). Change
`GET_STARTED_URL` there to update every "Get Started" button.

## Structure

- `src/routes/index.tsx` — landing page shell, metadata and section order.
- `src/routes/privacy.tsx`, `terms.tsx`, `security.tsx` — legal and security
  pages, sharing `src/components/legal-page.tsx`.
- `src/components/` — nav, hero + live console, platform strip, bento tiles, CTA
  and footer.
- `src/styles/app.css` — Tailwind theme tokens, shared keyframes and the
  scroll-driven reveal/watermark animations.
- `src/lib/motion.ts` — reduced-motion, visibility and scripted-sequence helpers.
- `src/lib/analytics.ts` — PostHog initialization.
- `src/lib/posthog-proxy.ts`, `src/middleware.ts` — PostHog reverse proxy.
- `public/.well-known/security.txt` — RFC 9116 security contact and policy.
