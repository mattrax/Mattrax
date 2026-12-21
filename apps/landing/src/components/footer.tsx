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

// Column headings label the link groups on small screens, where the groups
// stack into columns. On wider screens everything sits on one line and the
// headings stay available to assistive technology only.
const headingClass =
  "mb-1 font-mono text-[11px] leading-none tracking-[1.5px] text-[#6b6b6b] uppercase md:sr-only";

const listClass = "flex flex-col md:flex-row md:items-center md:gap-x-6";

export default function Footer() {
  return (
    <footer class="border-t border-[#1f1f1f] bg-ink text-white" data-surface="dark">
      <div class="shell flex flex-col-reverse gap-8 pt-9 pb-4 md:flex-row md:items-center md:justify-between md:gap-8 md:py-5">
        <p class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-t border-[#1f1f1f] pt-4 text-[12.5px] leading-[1.6] text-[#6b6b6b] md:justify-start md:gap-x-0 md:border-0 md:pt-0 md:text-[13px]">
          <span class="whitespace-nowrap">© {new Date().getFullYear()} Mattrax</span>
          <span aria-hidden="true" class="mx-1.5 hidden md:inline">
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

        <nav aria-label="Footer" class="w-full md:w-auto">
          <div class="grid grid-cols-2 gap-x-6 md:flex md:items-center md:gap-x-6">
            <div>
              <h2 id="footer-resources" class={headingClass}>
                Resources
              </h2>
              <ul aria-labelledby="footer-resources" class={listClass}>
                <li>
                  <a href={DOCS_URL} target="_self" class={mutedLinkClass}>
                    <span class="footer-link-label">Docs</span>
                  </a>
                </li>
                <li>
                  <a
                    href={GITHUB_URL}
                    target="_blank"
                    rel="noopener noreferrer"
                    class={`${mutedLinkClass} gap-[7px]`}
                  >
                    <GithubIcon class="size-[15px] shrink-0" />
                    <span class="footer-link-label">GitHub</span>
                  </a>
                </li>
                <li>
                  <a
                    href={DISCORD_URL}
                    target="_blank"
                    rel="noopener noreferrer"
                    class={discordLinkClass}
                  >
                    <DiscordIcon class="size-[15px] shrink-0" />
                    <span class="footer-link-label">Discord</span>
                  </a>
                </li>
              </ul>
            </div>
            <div>
              <h2 id="footer-legal" class={headingClass}>
                Legal
              </h2>
              <ul aria-labelledby="footer-legal" class={listClass}>
                <li>
                  <a href={SECURITY_URL} class={mutedLinkClass}>
                    <span class="footer-link-label">Security</span>
                  </a>
                </li>
                <li>
                  <a href={PRIVACY_URL} class={mutedLinkClass}>
                    <span class="footer-link-label">Privacy</span>
                  </a>
                </li>
                <li>
                  <a href={TERMS_URL} class={mutedLinkClass}>
                    <span class="footer-link-label">Terms</span>
                  </a>
                </li>
              </ul>
            </div>
          </div>
        </nav>
      </div>
    </footer>
  );
}