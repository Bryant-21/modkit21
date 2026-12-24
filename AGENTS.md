# ModBox21: guide for AI coding agents

For AI tools (Claude Code, Codex, Cursor, Copilot and others) working in this
repository, either on the toolkit's own code or on a mod with `modkit`. People
should start with [README.md](README.md).

## Hard rules

- **No game files** in the repository, in tests or in a pull request.
- **Never guess a FormID or EditorID.** Look it up with `modkit esp search` and
  `modkit esp get-record`.
- **Never edit `Plugins.txt` or write into a game's `Data` folder yourself.**
  `modkit mod deploy` does it, and only when the user asks. `--dry-run` shows
  what it would copy.

## Using modkit

Global options go **before** the command. Output is JSON by default; keep it
small with `--fields`, `--where` and `--limit`.

```powershell
modkit help search "precombine"        # find a command by what it does
modkit esp get-record --help           # one command's arguments
modkit --format compact --limit 20 esp search "<FO4_DIR>\Data\Fallout4.esm" "*Shotgun*" --type WEAP
modkit esp get-record "<FO4_DIR>\Data\Fallout4.esm" MQ101
```

Replace `<FO4_DIR>` with the path from `.env`. One plugin per call, so search
each DLC separately. Check for an existing command before you write a script.

To make a mod: `mod create`, then edit the YAML records in `mods/<Mod>/yaml/`
(one file per record), `esp build-mod`, `mod compile` for Papyrus. To see how a
record is written, export a similar one with `esp get-record --authoring`.

To find what is wrong with a mod: `build validate`, `data audit-yaml`,
`esp check-errors --no-fail`, `esp check-runtime-hazards --no-fail`, `esp diff`.
A clean report does not prove the mod works in game.

## Working on the toolkit

Windows x64 only. The README lists the build tools and what each folder holds.
Always name the package; the workspace is large.

```powershell
cargo check -p modkit_cli                 # fastest check while editing
cargo test -p mk_build <filter>           # only the tests you touched
cargo build --release -p modkit_cli       # target\release\modkit.exe
```

- A `modkit` command family is a module in `crates/modkit_cli/src/commands/`.
- A desktop workspace is a `crates/app_*` crate or a tool in `crates/app_tools`,
  registered in `crates/modbox21/src/registry.rs`.
- `creation-lib-rs/` is a submodule with its own workspace. Do not edit it here:
  library fixes are pull requests to
  [creation-lib-rs](https://github.com/Bryant-21/creation-lib-rs).
- Whole-game conversion is [bacup](https://github.com/Bryant-21/bacup).
- Match the code around you, keep the diff to the one problem, and comment only
  why something is done.

## Before the pull request

- Run the tests of each package you changed and list the commands.
- Say plainly what was not tested.
- Check the diff for game files and paths from the contributor's machine.
