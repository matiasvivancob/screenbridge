# CLAUDE.md

Read `AGENTS.md` (rules, architecture, build/deploy, gotchas), then `STATUS.md`, `TODO.md`, `IMPORTANTFILES.md`. They apply here in full.

Claude-specific:
- Owner's global instructions live in `~/.claude/CLAUDE.md` (preferred CLI tools: `rg`, `fd`, `bat`, `jq`; Gemini/Codex delegation). Memory: `~/.claude/projects/-Users-matiasvivancob/memory/` (see `screenbridge_app.md`, `ipad_vhid_bridge.md`).
- The "honey" skill may be active: minimal code, terse replies. Keep code, commands and identifiers exact.
- Use the scratchpad directory for temp files, not `/tmp`.
- Use the task list and finish each turn with a short recap of what is true and what is unverified.
- When you change behaviour, update `STATUS.md`/`TODO.md` in the same change and offer to update the memory file.
