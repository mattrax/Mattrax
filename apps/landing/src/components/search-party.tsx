/**
 * The 404 illustration: a tablet, a laptop and a phone searching for the
 * missing page with flashlights. Geometry matches the "404 G — Search Party"
 * frame in the landing design file, on a 1000 × 440 canvas.
 */
const torchClass = {
  tablet:
    "[transform-box:view-box] [transform-origin:104px_300px] motion-safe:animate-search-sweep",
  laptop:
    "[transform-box:view-box] [transform-origin:618px_286px] motion-safe:animate-search-sweep-laptop",
  phone:
    "[transform-box:view-box] [transform-origin:880px_290px] motion-safe:animate-search-sweep-phone",
} as const;

const eyesClass = {
  tablet:
    "[transform-box:fill-box] [transform-origin:center] motion-safe:animate-search-blink",
  laptop:
    "[transform-box:fill-box] [transform-origin:center] motion-safe:animate-search-blink-laptop",
  phone:
    "[transform-box:fill-box] [transform-origin:center] motion-safe:animate-search-blink-phone",
} as const;

export default function SearchParty() {
  return (
    <svg
      viewBox="0 0 1000 440"
      width="1000"
      height="440"
      overflow="visible"
      role="img"
      aria-label="404, page not found. A tablet, a laptop and a phone search for it with flashlights."
      class="h-auto w-full max-w-[1000px] text-ink"
    >
      <defs>
        <linearGradient
          id="search-beam-tablet"
          gradientUnits="userSpaceOnUse"
          x1="89.2"
          y1="276.3"
          x2="-80.4"
          y2="4.9"
        >
          <stop offset="0" stop-color="#f2c14e" stop-opacity="0.5" />
          <stop offset="1" stop-color="#f2c14e" stop-opacity="0" />
        </linearGradient>
        <linearGradient
          id="search-beam-laptop"
          gradientUnits="userSpaceOnUse"
          x1="621.9"
          y1="258.3"
          x2="663.6"
          y2="-38.8"
        >
          <stop offset="0" stop-color="#f2c14e" stop-opacity="0.5" />
          <stop offset="1" stop-color="#f2c14e" stop-opacity="0" />
        </linearGradient>
        <linearGradient
          id="search-beam-phone"
          gradientUnits="userSpaceOnUse"
          x1="895.7"
          y1="266.8"
          x2="1041"
          y2="51.2"
        >
          <stop offset="0" stop-color="#f2c14e" stop-opacity="0.5" />
          <stop offset="1" stop-color="#f2c14e" stop-opacity="0" />
        </linearGradient>
        <linearGradient id="search-screen" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stop-color="#ffffff" />
          <stop offset="1" stop-color="#f5f5f2" />
        </linearGradient>
      </defs>

      {/* Beams sit behind the 404 so it reads as lit from below. */}
      <path
        class={torchClass.tablet}
        data-device="tablet"
        d="M82.4 280.5 L95.9 272 L9.3 -51.2 L-170.2 61 Z"
        fill="url(#search-beam-tablet)"
      />
      <path
        class={torchClass.laptop}
        data-device="laptop"
        d="M614 257.2 L629.8 259.4 L762.4 -24.9 L564.9 -52.7 Z"
        fill="url(#search-beam-laptop)"
      />
      <path
        class={torchClass.phone}
        data-device="phone"
        d="M889 262.3 L902.3 271.3 L1113.6 100.2 L968.5 2.3 Z"
        fill="url(#search-beam-phone)"
      />

      <text
        x="500"
        y="184"
        text-anchor="middle"
        fill="currentColor"
        font-size="200"
        font-weight="700"
        letter-spacing="-10"
        class="font-sans"
      >
        404
      </text>

      <rect x="80" y="436" width="840" height="2" rx="1" fill="#e8e8e8" />
      <ellipse cx="205" cy="436" rx="75" ry="5" fill="#0a0a0a" fill-opacity="0.07" />
      <ellipse cx="500" cy="436" rx="110" ry="5" fill="#0a0a0a" fill-opacity="0.07" />
      <ellipse cx="807" cy="436" rx="48" ry="5" fill="#0a0a0a" fill-opacity="0.07" />

      <path
        d="M186 420 L186 432 L179 432 M224 420 L224 432 L231 432 M466 420 L466 432 L459 432 M534 420 L534 432 L541 432 M794 418 L794 432 L787 432 M820 418 L820 432 L827 432"
        fill="none"
        stroke="currentColor"
        stroke-width="5"
        stroke-linecap="round"
        stroke-linejoin="round"
      />

      <g>
        <rect x="140" y="250" width="130" height="172" rx="18" fill="currentColor" />
        <rect x="147" y="266" width="116" height="140" rx="8" fill="url(#search-screen)" />
        <circle cx="204.5" cy="258.5" r="2.5" fill="#3a3a36" />
        <g class={eyesClass.tablet} data-device="tablet">
          <ellipse cx="181.4" cy="327.2" rx="5.7" ry="7.2" fill="currentColor" />
          <circle cx="181.8" cy="324.2" r="1.9" fill="#ffffff" />
          <ellipse cx="221" cy="327.2" rx="5.7" ry="7.2" fill="currentColor" />
          <circle cx="221.3" cy="324.2" r="1.9" fill="#ffffff" />
        </g>
        <path
          d="M192.8 307.8 L179.2 313.2 M217.2 307.8 L230.8 313.2"
          fill="none"
          stroke="currentColor"
          stroke-width="3"
          stroke-linecap="round"
        />
        <ellipse cx="205" cy="345.5" rx="4.6" ry="5.7" fill="currentColor" />
      </g>

      <g>
        <path
          d="M430 290 H570 A12 12 0 0 1 582 302 V403 A3 3 0 0 1 579 406 H421 A3 3 0 0 1 418 403 V302 A12 12 0 0 1 430 290 Z"
          fill="currentColor"
        />
        <rect x="426" y="302" width="148" height="96" rx="4" fill="url(#search-screen)" />
        <circle cx="499.5" cy="296.5" r="2.5" fill="#3a3a36" />
        <path
          d="M402 406 L598 406 Q604 406 602 412 L600 418 Q599 422 594 422 L406 422 Q401 422 400 418 L398 412 Q396 406 402 406 Z"
          fill="currentColor"
        />
        <path d="M478 406 L522 406 L519 410 L481 410 Z" fill="#3a3a36" />
        <g class={eyesClass.laptop} data-device="laptop">
          <ellipse cx="481.6" cy="343.8" rx="6" ry="7.6" fill="currentColor" />
          <circle cx="482" cy="340.6" r="2" fill="#ffffff" />
          <ellipse cx="523.2" cy="343.8" rx="6" ry="7.6" fill="currentColor" />
          <circle cx="523.6" cy="340.6" r="2" fill="#ffffff" />
        </g>
        <path
          d="M487.2 323.4 L472.8 329 M512.8 323.4 L527.2 329"
          fill="none"
          stroke="currentColor"
          stroke-width="3.2"
          stroke-linecap="round"
        />
        <path
          d="M487.2 365 Q500 357 512.8 365"
          fill="none"
          stroke="currentColor"
          stroke-width="3.2"
          stroke-linecap="round"
        />
      </g>

      <g>
        <rect x="772" y="282" width="70" height="138" rx="16" fill="currentColor" />
        <rect x="777" y="287" width="60" height="128" rx="11" fill="url(#search-screen)" />
        <rect x="794" y="292" width="26" height="8" rx="4" fill="currentColor" />
        <g class={eyesClass.phone} data-device="phone">
          <ellipse cx="797.3" cy="343.1" rx="3.4" ry="4.4" fill="currentColor" />
          <circle cx="797.6" cy="341.2" r="1.2" fill="#ffffff" />
          <ellipse cx="821.3" cy="343.1" rx="3.4" ry="4.4" fill="currentColor" />
          <circle cx="821.5" cy="341.2" r="1.2" fill="#ffffff" />
        </g>
        <path
          d="M799.6 331.4 L791.4 334.6 M814.4 331.4 L822.6 334.6"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
        />
        <ellipse cx="807" cy="354.1" rx="2.8" ry="3.4" fill="currentColor" />
      </g>

      <path
        d="M146 344 Q112 336 104 300 M574 350 Q612 330 618 286 M838 348 Q876 330 880 290"
        fill="none"
        stroke="currentColor"
        stroke-width="5"
        stroke-linecap="round"
      />
      <g class={torchClass.tablet} data-device="tablet">
        <path d="M102.9 307.7 L111.4 302.4 L98.7 282.1 L90.2 287.4 Z" fill="#3a3a36" />
        <path d="M89.4 287.9 L99.5 281.6 L96.8 271.5 L81.5 281 Z" fill="currentColor" />
        <path d="M82.9 281.3 L96.5 272.9 L95.4 271.2 L81.8 279.6 Z" fill="#f2c14e" />
      </g>
      <g class={torchClass.laptop} data-device="laptop">
        <path d="M612.2 291.2 L622.1 292.6 L625.5 268.9 L615.6 267.5 Z" fill="#3a3a36" />
        <path d="M614.6 267.3 L626.4 269 L630.8 259.5 L613 257 Z" fill="currentColor" />
        <path d="M613.8 258.1 L629.7 260.4 L630 258.4 L614.1 256.2 Z" fill="#f2c14e" />
      </g>
      <g class={torchClass.phone} data-device="phone">
        <path d="M872.5 292.2 L880.8 297.8 L894.2 277.9 L885.9 272.3 Z" fill="#3a3a36" />
        <path d="M885.1 271.7 L895 278.4 L903.1 271.8 L888.2 261.8 Z" fill="currentColor" />
        <path d="M888.5 263.1 L901.7 272.1 L902.8 270.4 L889.6 261.5 Z" fill="#f2c14e" />
      </g>

      <g class="max-sm:hidden">
        <rect x="672" y="222" width="136" height="34" rx="12" fill="#ffffff" stroke="#e8e8e8" />
        <path d="M752 255 L768 274 L770 255 Z" fill="#ffffff" />
        <path d="M752.5 255.5 L768 274 L770 255.5" fill="none" stroke="#e8e8e8" />
        <text x="685" y="243.5" font-size="13" fill="#6b6b6b" class="font-sans">
          Not in Downloads.
        </text>
      </g>
    </svg>
  );
}
