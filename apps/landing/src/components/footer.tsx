import {
  AUTHOR_URL,
  BRAND_URL,
  DISCORD_URL,
  DOCS_URL,
  GITHUB_URL,
  LEGAL_URL,
} from "~/lib/links";
import { BookOpenIcon, DiscordIcon, GithubIcon, PaletteIcon, ScaleIcon } from "./icons";

const linkClass =
  "footer-link inline-flex min-h-11 touch-manipulation items-center rounded-sm text-[15px] leading-none outline-none transition-colors duration-150 ease-out active:opacity-70 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-white md:text-[13.5px]";

const mutedLinkClass = `${linkClass} text-[#a3a3a3] hover:text-white md:text-[#8a8a8a]`;

const discordLinkClass = `${linkClass} gap-[7px] text-[#a3a3a3] hover:text-[#5865F2] md:text-[#8a8a8a]`;

export default function Footer() {
  return (
    <footer class="relative z-41 border-t border-[#1f1f1f] bg-ink text-white">
      <div class="shell flex flex-col-reverse items-center gap-3 pt-5 pb-2 text-center md:flex-row md:items-center md:justify-between md:gap-8 md:py-4 md:text-left">
        <p class="text-[12.5px] leading-[1.6] text-[#8a8a8a]">
          <span class="whitespace-nowrap">© {new Date().getFullYear()} Mattrax</span>
          <span aria-hidden="true" class="mx-1.5">
            ·
          </span>
          <span class="whitespace-nowrap">
            Created by{" "}
            <a
              href={AUTHOR_URL}
              target="_blank"
              rel="noopener noreferrer"
              class="footer-link -my-3.5 rounded-sm py-3.5 text-[#a3a3a3] outline-none transition-colors duration-150 ease-out hover:text-white focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-white"
            >
              <span class="footer-link-label">Oscar Beaumont</span>
            </a>
          </span>
        </p>

        <nav aria-label="Footer" class="flex flex-wrap items-center justify-center gap-x-5 md:justify-start md:gap-x-6">
          <a href={DOCS_URL} target="_self" class={`${mutedLinkClass} gap-[7px]`}>
            <BookOpenIcon class="size-[15px] shrink-0" />
            <span class="footer-link-label">Docs</span>
          </a>
          <a
            href={GITHUB_URL}
            target="_blank"
            rel="noopener noreferrer"
            class={`${mutedLinkClass} gap-[7px]`}
          >
            <GithubIcon class="size-[15px] shrink-0" />
            <span class="footer-link-label">GitHub</span>
          </a>
          <a
            href={DISCORD_URL}
            target="_blank"
            rel="noopener noreferrer"
            class={discordLinkClass}
          >
            <DiscordIcon class="size-[15px] shrink-0" />
            <span class="footer-link-label">Discord</span>
          </a>
          <a href={BRAND_URL} class={`${mutedLinkClass} gap-[7px]`}>
            <PaletteIcon class="size-[15px] shrink-0" />
            <span class="footer-link-label">Brand</span>
          </a>
          <a href={LEGAL_URL} class={`${mutedLinkClass} gap-[7px]`}>
            <ScaleIcon class="size-[15px] shrink-0" />
            <span class="footer-link-label">Legal</span>
          </a>
        </nav>
      </div>
    </footer>
  );
}
