import { SELF_HOSTING_URL } from "~/lib/links";
import { ArrowRightIcon, DockerIcon } from "../icons";

export default function SelfHostTile() {
  return (
    <article
      class="bt-tile bt-tile--self-host reveal"
      data-tile="self-host"
      aria-labelledby="bento-self-host-title"
    >
      <p class="bt-kicker">Cloud or self-hosted</p>
      <h3 id="bento-self-host-title" class="bt-title">
        We run it, or you do.
      </h3>
      <p class="bt-body">
        Mattrax Cloud takes care of hosting for you. When compliance means your data has to stay
        in-house, run the same open-source server on your own infrastructure.
      </p>

      <a class="bt-self-host-link" href={SELF_HOSTING_URL} target="_self">
        <span class="bt-docker-mark" aria-hidden="true">
          <DockerIcon class="bt-docker-icon" />
        </span>
        <span class="bt-docker-copy">
          <span class="bt-docker-label">Self-hosting guide</span>
          <code class="bt-docker-image">ghcr.io/mattrax/mattrax</code>
        </span>
        <ArrowRightIcon class="bt-docker-arrow" />
      </a>
    </article>
  );
}
