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
            Everything you need to
            <br class="bt-title-break" /> trust what's on your devices.
          </h2>
          <p class="bt-lede">
            Observability, review and rollback built into one tool, for every major OS.
          </p>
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
