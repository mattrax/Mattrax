import { For } from "solid-js";
import {
  LaptopIcon,
  MonitorIcon,
  SmartphoneIcon,
  TabletSmartphoneIcon,
} from "./icons";

const PLATFORMS = [
  { name: "Windows", icon: MonitorIcon },
  { name: "macOS", icon: LaptopIcon },
  { name: "iOS & iPadOS", icon: TabletSmartphoneIcon },
  { name: "Android", icon: SmartphoneIcon },
] as const;

export default function PlatformStrip() {
  return (
    <div class="border-y border-hairline">
      <div class="shell flex flex-col items-center justify-center gap-2 py-3.5 sm:flex-row sm:gap-x-4 sm:py-[17px] lg:gap-x-9">
        <p class="shrink-0 font-mono text-[13px] leading-none whitespace-nowrap text-ink-muted">
          Works with
        </p>
        <ul
          aria-label="Supported platforms"
          class="grid grid-cols-[auto_auto] justify-center gap-x-2 gap-y-1 sm:flex sm:flex-wrap sm:items-center sm:justify-center sm:gap-x-2 md:gap-x-4 lg:gap-x-6"
        >
          <For each={PLATFORMS}>
            {(platform) => (
              <li class="group flex cursor-default items-center gap-2.5 rounded-full px-2.5 py-1.5 transition-[background-color] duration-150 ease-out hover:bg-tile sm:px-3">
                <platform.icon class="size-[17px] shrink-0 text-ink-muted transition-[color] duration-150 ease-out group-hover:text-ink" />
                <span class="font-sans text-[16px] leading-none font-medium whitespace-nowrap text-ink">
                  {platform.name}
                </span>
              </li>
            )}
          </For>
        </ul>
      </div>
    </div>
  );
}
