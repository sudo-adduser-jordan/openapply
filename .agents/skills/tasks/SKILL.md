---
name: tasks
description: Writes Taskfile.yml automation with commands inlined in each task, the standard install/build/update/remove/setup/migrate/start/stop/dev set, and colored logging on every command. Use when creating or editing task automation.
---

# Tasks Skill

## Instructions

Reference: https://taskfile.dev/docs/reference/schema

- Do not use external scripts.
- Use the default command set:

  - `install`
  - `build`
  - `update`
  - `remove`
  - `setup`
  - `migrate`
  - `start`
  - `stop`
  - `dev`

- Add colored logging.
- Write the command content inline in the task.

## Example

```yaml
version: '3'

tasks:
  install:
    desc: Install dependencies
    cmds:
      - printf '\033[1;34minstall\033[0m %s\n' 'installing dependencies'
      - npm install
```
