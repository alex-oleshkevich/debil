# Run the Codex tests against the real model

The Codex account used for testing was out of quota until 27 December 2026, so everything was tested against the real `codex app-server` with a mock Responses server. Still unproven with a real model:

- approvals in Code mode with the prompts a real model produces
- Smart mode (`on-request` with `auto_review`)
- plan mode instructions

**Done when** step 6 of the live script in [GRILLING.md](../history/GRILLING.md) passes with a real model.
