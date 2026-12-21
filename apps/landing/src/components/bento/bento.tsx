import ActionsTile from "./actions-tile";
import ConfigTile from "./config-tile";
import ObserveTile from "./observe-tile";
import RolloutTile from "./rollout-tile";
import SelfHostTile from "./self-host-tile";
import "./bento.css";

export default function Bento() {
  return (
    <section id="bento" aria-labelledby="bento-title" class="bt-bento">
      <div class="shell bt-inner">
        <div class="bt-head reveal">
          <h2 id="bento-title" class="bt-heading">
            Stay in control
            <br class="bt-title-break" /> of every device.
          </h2>
        </div>

        <div class="bt-row-1">
          <ObserveTile />
          <ActionsTile />
        </div>

        <div class="bt-row-2">
          <ConfigTile />
          <RolloutTile />
          <SelfHostTile />
        </div>
      </div>
    </section>
  );
}
