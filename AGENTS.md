# Mattrax

You are an agent tasked with working on Mattrax, a modern mobile device management system supporting Windows, Apple and Android devices using the native management system.

The product is open-source and is designed to be easy to self-host with minimal dependencies. It is designed from the ground up to be agent-first, this means going especially hard into GitOps as agents work well with code.
One important part of agent-first is ensuring changes are tracked and can be review and rolled back to ensure humans are apoproving changes. We need to focus on highlighting impact and potential mistakes to the human before they cause issues. We also need to focus on ensuring agents can get the data it needs to debug issues like policies not applying on a per-device basis. This will give it an extremely strong feedback look.

We also want to introduce static tooling which is designed to validate agent outputs and give it a strong feedback loop to validate it's own work prior to it being deployed. This will help us determine impact too.

We also want our solution to be proactive. I want administrators to define automations and systems to help them do their job more effectively.

## Concepts

- tenant (how does creation and GitHub linking work) -> if this is managed in infra configuration how does this work???
  - account
  - devices
  - deployment
    - configuration, software, etc.
- secrets

- files??? or are they part of deployment???

You should avoid introducing concepts without me approving them. Ensure they are cleanly documented here.

## Style

Avoid useless tests. Especially ones which validate external libraries, or are tautological.
