import { SELF_HOSTING_URL } from "~/lib/links";
import { ArrowRightIcon, DockerIcon } from "../icons";

export default function SelfHostTile() {
  return (
    <article
      class="bt-tile bt-tile--self-host reveal"
      data-tile="self-host"
      aria-labelledby="bento-self-host-title"
    >
      <p class="bt-kicker">Self-hosted or cloud</p>
      <h3 id="bento-self-host-title" class="bt-title">
        Run it on your own server.
      </h3>
      <p class="bt-body">One container on GitHub Container Registry. Or let us run it for you.</p>

      <a class="bt-self-host-link" href={SELF_HOSTING_URL} target="_self">
        <span class="bt-docker-mark" aria-hidden="true">
          <DockerIcon class="bt-docker-icon" />
        </span>
        <span class="bt-docker-copy">
          <span class="bt-docker-label">Self-hosting docs</span>
          <code class="bt-docker-image">ghcr.io/mattrax/mattrax</code>
        </span>
        <ArrowRightIcon class="bt-docker-arrow" />
      </a>
    </article>
  );
}
