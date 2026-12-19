import {
  AUTHOR_URL,
  DISCORD_URL,
  GITHUB_URL,
  PRIVACY_URL,
  SECURITY_URL,
} from "~/lib/links";
import { GithubIcon } from "./icons";

const linkClass =
  "footer-link inline-flex min-h-11 touch-manipulation items-center rounded-sm text-[13.5px] leading-none outline-none transition-colors duration-150 ease-out active:opacity-70 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-white";

export default function Footer() {
  return (
    <footer class="border-t border-[#1f1f1f] bg-ink text-white">
      <div class="shell flex flex-col items-start justify-between gap-0.5 pt-1 pb-0 sm:flex-row sm:items-center sm:gap-4 sm:py-3">
        <p class="flex flex-wrap items-center gap-x-[5px] text-[13.5px] leading-none text-[#8a8a8a]">
          <span>Created by</span>
          <a
            href={AUTHOR_URL}
            target="_blank"
            rel="noopener noreferrer"
            class={`${linkClass} text-white hover:text-[#d4d4d4]`}
          >
            <span class="footer-link-label">Oscar Beaumont</span>
          </a>
        </p>

        <nav aria-label="Footer">
          <ul class="flex flex-wrap items-center gap-x-6 gap-y-0">
            <li>
              <a
                href={GITHUB_URL}
                target="_blank"
                rel="noopener noreferrer"
                class={`${linkClass} gap-[7px] text-white hover:text-[#d4d4d4]`}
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
                class={`${linkClass} text-[#8a8a8a] hover:text-white`}
              >
                <span class="footer-link-label">Discord</span>
              </a>
            </li>
            <li>
              <a href={SECURITY_URL} class={`${linkClass} text-[#8a8a8a] hover:text-white`}>
                <span class="footer-link-label">Security</span>
              </a>
            </li>
            <li>
              <a href={PRIVACY_URL} class={`${linkClass} text-[#8a8a8a] hover:text-white`}>
                <span class="footer-link-label">Privacy</span>
              </a>
            </li>
          </ul>
        </nav>
      </div>
    </footer>
  );
}
