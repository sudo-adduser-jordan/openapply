---
name: tools
description: Tool-usage rule that forbids sleep and any waiting via timers. Use whenever a task appears to need a delay, a retry, or a poll for background work.
---

# Tools Skill

## Instructions

- Never use sleep.
- Instead of waiting, rely on the harness: background commands report completion,
  automations schedule later work, and subagents run in parallel.
