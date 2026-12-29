import { Link, Meta, Title } from "@solidjs/meta";
import { SITE_URL, X_HANDLE } from "~/site/links";

export interface SeoProps {
  /** The `<title>`, written for search results. */
  title: string;
  /** The meta description, written for search results. */
  description: string;
  /** Site-relative path of the page, such as `/legal/privacy`. */
  path: string;
  /** Title for link previews, when it should differ from `title`. */
  socialTitle?: string;
  /** Description for link previews, when it should differ from `description`. */
  socialDescription?: string;
  /** Alt text for the page's OpenGraph image. */
  imageAlt?: string;
}

/**
 * Where a page's OpenGraph image lives. `scripts/build-seo.mjs` renders every
 * image referenced this way after the build, except the hand-designed
 * `public/og/home.png`. The docs config uses the same scheme.
 */
export function ogImageUrl(path: string) {
  const slug = path.replaceAll(/^\/+|\/+$/g, "");
  return `${SITE_URL}/og/${slug || "home"}.png`;
}

/** Search and link-preview metadata for one landing page. */
export default function Seo(props: SeoProps) {
  const url = () => `${SITE_URL}${props.path}`;
  const image = () => ogImageUrl(props.path);
  const socialTitle = () => props.socialTitle ?? props.title;
  const socialDescription = () => props.socialDescription ?? props.description;
  const imageAlt = () => props.imageAlt ?? socialTitle();

  return (
    <>
      <Title>{props.title}</Title>
      <Meta name="description" content={props.description} />
      <Link rel="canonical" href={url()} />

      <Meta property="og:type" content="website" />
      <Meta property="og:site_name" content="Mattrax" />
      <Meta property="og:locale" content="en_US" />
      <Meta property="og:url" content={url()} />
      <Meta property="og:title" content={socialTitle()} />
      <Meta property="og:description" content={socialDescription()} />
      <Meta property="og:image" content={image()} />
      <Meta property="og:image:type" content="image/png" />
      <Meta property="og:image:width" content="1200" />
      <Meta property="og:image:height" content="630" />
      <Meta property="og:image:alt" content={imageAlt()} />

      <Meta name="twitter:card" content="summary_large_image" />
      <Meta name="twitter:site" content={X_HANDLE} />
      <Meta name="twitter:title" content={socialTitle()} />
      <Meta name="twitter:description" content={socialDescription()} />
      <Meta name="twitter:image" content={image()} />
      <Meta name="twitter:image:alt" content={imageAlt()} />
    </>
  );
}