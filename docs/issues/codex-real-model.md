# Run the Codex tests against the real model

The Codex account used for testing is out of quota until 27 December 2026, 07:39. Turns end with `usageLimitExceeded`, which the app shows as a blocked session.

Everything else was tested against the real `codex app-server` with a mock Responses server. Still unproven with a real model:

- approvals in Code mode with the prompts a real model produces
- Smart mode (`on-request` with `auto_review`)
- plan mode instructions

**Done when** step 6 of the live script in [GRILLING.md](../GRILLING.md) passes with a real model.
