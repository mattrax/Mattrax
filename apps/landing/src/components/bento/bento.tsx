import ActionsTile from "./actions-tile";
import ConfigTile from "./config-tile";
import ObserveTile from "./observe-tile";
import RolloutTile from "./rollout-tile";
import SelfHostTile from "./self-host-tile";

export default function Bento() {
  return (
    <section
      id="bento"
      aria-labelledby="bento-title"
      class="scroll-mt-4 py-16 font-sans text-ink sm:py-20 lg:py-[88px]"
    >
      <div class="shell flex flex-col gap-4">
        <div class="reveal flex flex-col gap-4 pb-4 lg:flex-row lg:items-end lg:justify-between lg:gap-6 lg:pb-6">
          <h2
            id="bento-title"
            class="m-0 font-sans text-[clamp(2rem,1.25rem_+_2.4vw,2.75rem)] leading-[1.09] font-semibold tracking-[-0.036em] text-ink text-balance focus:outline-none"
          >
            Stay in control
            <br class="hidden lg:inline" /> of every device.
          </h2>
        </div>

        <div class="grid grid-cols-1 gap-4 min-[1180px]:grid-cols-[minmax(0,840fr)_minmax(0,472fr)] min-[1180px]:[&>article]:min-h-[330px]">
          <ObserveTile />
          <ActionsTile />
        </div>

        <div class="grid grid-cols-1 gap-4 lg:grid-cols-3 min-[1180px]:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_340px] min-[1180px]:[&>article]:min-h-[375px]">
          <ConfigTile />
          <RolloutTile />
          <SelfHostTile />
        </div>
      </div>
    </section>
  );
}
