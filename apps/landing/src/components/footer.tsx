import {
  AUTHOR_URL,
  DISCORD_URL,
  GITHUB_URL,
  PRIVACY_URL,
  SECURITY_URL,
  TERMS_URL,
} from "~/lib/links";
import { GithubIcon } from "./icons";

const linkClass =
  "footer-link inline-flex min-h-10 sm:min-h-11 touch-manipulation items-center rounded-sm text-[14px] leading-none outline-none transition-colors duration-150 ease-out active:opacity-70 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-white sm:text-[13.5px]";

export default function Footer() {
  return (
    <footer class="border-t border-[#1f1f1f] bg-ink text-white">
      <div class="shell flex flex-col-reverse gap-3 pt-3 pb-5 sm:flex-row sm:items-center sm:justify-between sm:gap-8 sm:py-5">
        <p class="border-t border-[#1f1f1f] pt-5 text-[12.5px] leading-[1.6] text-[#6b6b6b] sm:border-0 sm:pt-0 sm:text-[13px]">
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

        <nav aria-label="Footer" class="w-full sm:w-auto">
          <div class="flex flex-col sm:flex-row sm:items-center sm:gap-x-6">
            <ul class="flex items-center gap-x-5 sm:gap-x-6">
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
            </ul>
            <ul class="flex items-center gap-x-5 sm:gap-x-6">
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
              <li>
                <a href={TERMS_URL} class={`${linkClass} text-[#8a8a8a] hover:text-white`}>
                  <span class="footer-link-label">Terms</span>
                </a>
              </li>
            </ul>
          </div>
        </nav>
      </div>
      <div class="footer-edge" aria-hidden="true" />
    </footer>
  );
}
