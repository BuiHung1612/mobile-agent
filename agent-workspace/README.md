# agent-workspace

Knowledge for agents that drive apps with mobipilot. One folder per app on this machine, not one map per app repository.

**The skills are local and are not committed.** The apps are local projects, so `agent-workspace/domain-skills/` is git-ignored. This README is the only tracked file here; it documents the convention.

```
agent-workspace/domain-skills/<app>/skill.md
```

## Rules

- A skill is data and prose, not code. No scripts are executed from here.
- Never put credentials, tokens, session cookies, personal emails or internal hostnames in a skill. Name the variable or the file that holds them (for example `.env.qa-db` in the app repo).
- Every entry says when and on which build it was last verified. An entry with no date is a hint, not a fact.
- Deep links and selectors live in the `verify:` block of the front matter so they can be re-checked by a script (`mobipilot skills verify`, planned). Keep that block machine-readable.
- Verified beats ported. Mark what you ran as `verified`, the rest as `unverified`.
- New gotcha found during a run: add it under "Gotchas" with the date and the repro, in the same change that fixes the run's report.
