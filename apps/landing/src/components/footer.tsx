import {
  AUTHOR_URL,
  DISCORD_URL,
  DOCS_URL,
  GITHUB_URL,
  PRIVACY_URL,
  SECURITY_URL,
  TERMS_URL,
} from "~/lib/links";
import { DiscordIcon, GithubIcon } from "./icons";

const linkClass =
  "footer-link inline-flex min-h-11 touch-manipulation items-center rounded-sm text-[15px] leading-none outline-none transition-colors duration-150 ease-out active:opacity-70 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-white md:text-[13.5px]";

const mutedLinkClass = `${linkClass} text-[#a3a3a3] hover:text-white md:text-[#8a8a8a]`;

const discordLinkClass = `${linkClass} gap-[7px] text-[#a3a3a3] hover:text-[#5865F2] md:text-[#8a8a8a]`;

const legalLinkClass =
  "footer-link inline-flex min-h-11 touch-manipulation items-center rounded-sm text-[12.5px] leading-none text-[#8a8a8a] outline-none transition-colors duration-150 ease-out hover:text-white active:opacity-70 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-white md:min-h-0 md:py-1 md:text-[12px]";

export default function Footer() {
  return (
    <footer class="border-t border-[#1f1f1f] bg-ink text-white" data-surface="dark">
      <div class="shell flex flex-col gap-5 pt-8 pb-3 md:gap-5 md:pt-6 md:pb-5">
        <nav aria-label="Footer" class="flex flex-wrap items-center gap-x-5 md:gap-x-6">
          <a href={DOCS_URL} target="_self" class={mutedLinkClass}>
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
        </nav>

        <div class="flex flex-col gap-2 border-t border-[#1f1f1f] pt-4 md:flex-row md:items-center md:justify-between md:gap-6">
          <p class="flex flex-wrap items-center gap-x-2 gap-y-1 text-[12.5px] leading-[1.6] text-[#6b6b6b]">
            <span class="whitespace-nowrap">© {new Date().getFullYear()} Mattrax</span>
            <span aria-hidden="true">·</span>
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

          <nav aria-label="Legal" class="flex flex-wrap items-center gap-x-3">
            <a href={SECURITY_URL} class={legalLinkClass}>
              Security
            </a>
            <span aria-hidden="true" class="text-[#3a3a3a]">
              ·
            </span>
            <a href={PRIVACY_URL} class={legalLinkClass}>
              Privacy
            </a>
            <span aria-hidden="true" class="text-[#3a3a3a]">
              ·
            </span>
            <a href={TERMS_URL} class={legalLinkClass}>
              Terms
            </a>
          </nav>
        </div>
      </div>
    </footer>
  );
}
