---
name: commits
description: "Enforces tag-prefixed commit messages in the form `tag: statement of change` with no description, using add/update/remove/move/feature/fix/style/version and proposing a new tag when none fit. Use whenever writing a git commit message."
---

# Commits Skill

## Instructions

- Never write descriptions.
- Use the user defined commit message format: `tag: statement of change`
- Use one of the default tags:

```sh
add:
update:
remove:
move:
feature:
fix:
style:
version:
```

- If a tag does not exist in the list above, suggest one and wait for approval before
  using it.
- The message is the tag, a colon, and the statement of change — nothing else.
- Always commit to the current branch.
- Never create a new branch unless asked.
- Do not push.

## Examples

```sh
add: skills catalog
update: branch cleanup notes
remove: unused themes
move: scripts into taskfile
feature: skill discovery cache
fix: branch detection in post-checkout
```
