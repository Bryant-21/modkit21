# ModBox21 (modkit21)

ModBox21 is a modding toolkit for Bethesda games, written in Rust. It has two
programs:

- **`modkit.exe`**, a command line tool. It reads and writes plugins (ESP, ESM,
  ESL), NIF meshes, Havok files, BA2 and BSA archives, SWF menus, textures and
  materials. It also builds, packs and deploys mods.
- **`ModBox21.exe`**, a desktop app with one window and many workspaces: mod
  builder, mod manager, ESP editor, NIF editor, Papyrus editor, texture, audio,
  mesh, animation and archive tools.

Fallout 4 is the main target. The tools also read Fallout 76, Skyrim Special
Edition, Starfield, Fallout 3, Fallout: New Vegas and Oblivion data.

Converting a whole game into Fallout 4 lives in the sibling app,
[bacup](https://github.com/Bryant-21/bacup). Both apps are built on the
libraries in [creation-lib-rs](https://github.com/Bryant-21/creation-lib-rs),
which this repository includes as the `creation-lib-rs/` submodule.

Since 2.0 there is no Python. The last Python version is the `python-final` tag
and the releases marked "Legacy (Python)".

## Contents

- [Get started](#get-started)
- [The modkit command line](#the-modkit-command-line)
- [The desktop app](#the-desktop-app)
- [Build from source](#build-from-source)
- [Contributing](#contributing)
- [Acknowledgements](#acknowledgements)
- [License](#license)

## Get started

Download a release zip from the GitHub releases page, or build from source
(below). Then tell the tools where your games are:

```powershell
.\modkit.exe setup
```

`setup` opens a window and writes `toolkit_settings.json` and `.env`. You can
also copy `.env.example` to `.env` and edit it by hand. The
game folders use these keys, one pair per game:

| Game | Install folder | BA2-extracted folder (optional) |
|---|---|---|
| Fallout 4 | `FO4_DIR` | `FO4_EXTRACTED_DIR` |
| Skyrim SE | `SKYRIMSE_DIR` | `SKYRIMSE_EXTRACTED_DIR` |
| Starfield | `STARFIELD_DIR` | `STARFIELD_EXTRACTED_DIR` |
| Fallout 76 | `FO76_DIR` | `FO76_EXTRACTED_DIR` |
| Fallout 3 | `FO3_DIR` | `FO3_EXTRACTED_DIR` |
| Fallout: New Vegas | `FONV_DIR` | `FONV_EXTRACTED_DIR` |

Quote every value that has a space in it. `MOD_PREFIX` is the prefix for new mod
names and EditorIDs. To compile Papyrus you need the Fallout 4 Creation Kit,
which installs the Papyrus compiler.

### A first mod

```powershell
# mods\MyPrefix_MyMod\ with yaml\, data\, Scripts\Source\User\ and a .game file
.\modkit.exe --game fo4 mod create MyPrefix_MyMod

# build the plugin from mods\MyPrefix_MyMod\yaml\ (it validates first)
.\modkit.exe esp build-mod MyPrefix_MyMod

# compile the mod's Papyrus scripts into data\Scripts\
.\modkit.exe mod compile MyPrefix_MyMod

# build, pack BA2 archives and copy everything into the game's Data folder
.\modkit.exe mod deploy MyPrefix_MyMod

# remove what deploy copied
.\modkit.exe mod undeploy MyPrefix_MyMod
```

A mod's records live as YAML files under `mods/<Mod>/yaml/`, one file per
record. Patch plugins live under `mods/<Mod>/patches/<Patch>/yaml/` and build
with `esp build-mod <Mod> --patch <Patch>` or `--all`.

The game for a command comes from `--game`, then the mod's `.game` file, then
`DEFAULT_GAME` in `.env`, then `fo4`.

## The modkit command line

Global options go before the command:

```powershell
.\modkit.exe --format table --limit 20 esp search "<FO4_DIR>\Data\Fallout4.esm" "*Shotgun*" --type WEAP
```

Output is JSON by default. `--format` also takes `pretty`, `compact`, `table`
and `jsonl`. `--fields`, `--where`, `--limit`, `--offset`, `--count-only`,
`--group-by` and `--output` filter or save a report without a script, for
example `--fields editor_id,form_id`.

You never need to remember a command name:

```powershell
.\modkit.exe help search "precombine"     # find commands by what they do
.\modkit.exe esp --help                   # every command in a family
.\modkit.exe esp get-record --help        # one command's arguments
.\modkit.exe capabilities                 # every command and parameter, as JSON
```

### Command families

| Family | What it does | Example |
|---|---|---|
| `esp` | Read, search, query, diff, check, export, import and build plugins | `modkit esp get-record Fallout4.esm MQ101` |
| `mod` | Create, import, compile, deploy, undeploy, translate and release mods | `modkit mod deploy MyPrefix_MyMod --dry-run` |
| `build` | Extract game data, pack archives, validate a mod's FormKey references, pack and unpack HKX | `modkit build validate MyPrefix_MyMod` |
| `data` | Audit mod YAML against a game's field list, show schema layouts, trace conversion provenance | `modkit data audit-yaml MyPrefix_MyMod` |
| `nif` | Inspect and edit NIF meshes: blocks, skinning, collision, partitions, validation, render | `modkit nif inspect --path meshes\example.nif` |
| `archive` | List and extract BA2 and BSA archives | `modkit archive list "Fallout4 - Meshes.ba2"` |
| `texture` | Inspect DDS files, recolor, convert PBR texture sets to Fallout 4 | `modkit texture inspect example_d.dds` |
| `material` | Upgrade Fallout 4 materials and texture sets to BGSM v22 | `modkit material upgrade-v22 --help` |
| `havok` | Inspect and compare HKX behavior graphs and packfiles | `modkit havok inspect example.hkx` |
| `behavior` | Report on a behavior graph: events, variables, states, clips, missing references | `modkit behavior report example.hkx` |
| `anim` | Check, sample, render and retarget animation clips | `modkit anim check clip.hkx` |
| `cloth` | Author Fallout 4 Havok cloth: inspect, extract, bake, solve, validate | `modkit cloth inspect outfit.nif` |
| `weapon` | Fit a new weapon onto a vanilla weapon's animations | `modkit weapon fit --help` |
| `swf` | Inspect, extract, render and pack SWF menus, and build a shape index | `modkit swf inspect example.swf` |
| `world` | List, inspect and render worldspaces | `modkit world list-worldspaces --plugin Fallout4.esm` |
| `previs` | Find cells whose precombines or previs a load order broke, and rebuild them | `modkit previs check --help` |
| `ck` | Creation Kit automation: previs, dialogue export, AnimTextData | `modkit ck --help` |
| `manager` | The mod manager: libraries, instances, profiles, installs, launching the game | `modkit manager status` |
| `save` | F4SE co-save files: list each plugin's data, strip one plugin's data | `modkit save cosave --help` |
| `git` | Commit, push, pull and init a mod's own git repository | `modkit git --help` |
| `setup`, `doctor`, `version` | First-run setup, build and index freshness, version | `modkit doctor` |

`re` queries a reverse-engineering symbol database; the database and its ingest
tools are not part of this repository. `regen` drives a developer A/B harness
that is not published.

### Diagnosing a plugin

These commands are the first stop when a mod or a converted plugin misbehaves.
None of them change the plugin.

```powershell
modkit esp check-errors MyMod.esp --no-fail            # xEdit-style errors
modkit esp check-runtime-hazards MyMod.esp --no-fail   # known Fallout 4 load crashes
modkit esp diff Old.esp New.esp --type QUST            # record-level diff
modkit esp explain MyMod.esp MyQuest                   # follow references, scripts and assets
modkit esp get-record MyMod.esp MyQuest --authoring    # the record as authoring YAML fields
modkit build validate MyPrefix_MyMod                   # unresolved FormKeys in the YAML
```

Quest tools: `esp quest-status` (start wiring and empty Papyrus bodies for each
quest), `esp quest-dialogue` (the topics and responses a quest owns) and
`esp quest-papyrus` (the full script dependency closure of a quest).

A clean report does not prove a mod works in game.

## The desktop app

`ModBox21.exe` opens one workspace at a time from its Workspace menu:

| Menu | Workspaces |
|---|---|
| Top | Mod Builder, Modlist Manager, ESP Editor, NIF Editor, Papyrus, SWF Editor |
| Textures | Palette, Materials, Material Copier, BGSM v22+ Upgrader, Texture Upgrader, DDS Inspector, DDS to PNG, DDS Resizer, Color Report, Image Utils, Image Upscaler, Image Quantizer |
| Audio | Recorder (voice changer), Voice Browser, Audio Extractor, Gun Fire Generator, Laser Beam Generator |
| Mesh | Weights, Cloth, Vehicle Maker |
| Animations | Bulk Editor, Scope Aligner |
| Havok | Behavior Graph, Annotation Extractor, HKX Packer, PS4 / HKX Converter |
| NIF | NIF Validator, NIF Collision Generator, NIF to FBX |
| Mod Tools | SubGraph Maker, BSA Viewer, BSA Extractor, Mass BSA, Archlist Creator, Folder Renamer, Modlist Merger, Verified Creations, Tales Catalogs, RE Database |

The World Viewer, Worldspace Export, LOD Generator, Previs and Precombines,
HKX Viewer and PlayStation Converter workspaces are also built in.
`crates/modbox21/src/registry.rs` lists them all; each workspace is its own
crate under `crates/app_*` or a tool in `crates/app_tools`.

Some tools read Fallout 4 files from `resource/`. They are game files, so this
repository does not ship them; copy them from your own game:

| File in `resource/` | Used by | Where it comes from |
|---|---|---|
| `skeleton.nif` | Scope Aligner | `Meshes\Actors\Character\CharacterAssets\skeleton.nif` in `Fallout4 - Meshes.ba2` |
| `skeleton.hkx` | Bulk Editor examples and tests | the same folder in `Fallout4 - Animations.ba2` |
| `skeleton.xml` | Bulk Editor, Scope Aligner | `modkit build unpack-hkx skeleton.hkx` |
| `SubGraphData_*.txt` | SubGraph Maker | `Meshes\Actors\` in `Fallout4 - Meshes.ba2` |

`modkit archive extract <archive> <path> --output-dir resource` pulls one file
out of an archive.

## Build from source

You need:

- Windows x64
- the stable Rust toolchain (`rustup`)
- Visual Studio Build Tools with the "Desktop development with C++" workload
  (MSVC and the Windows SDK; DirectXTex and other C++ code compile with it)
- FreeType from [vcpkg](https://vcpkg.io) for the UI fonts:
  `vcpkg install freetype[core]:x64-windows-static`, with `VCPKG_ROOT` set to
  your vcpkg folder
- only to launch modded games from the mod manager of a source build: CMake and
  Visual Studio 2026 (its Build Tools are enough). Release zips need neither.

```powershell
git clone --recursive https://github.com/Bryant-21/modkit21.git
cd modkit21
cargo build --release -p modkit_cli -p modbox21
```

If you cloned without `--recursive`, run `git submodule update --init`. The
programs land in `target\release\` as `modkit.exe` and `modbox21.exe`.
Run them from inside the checkout: they find `resource\` and the other runtime
files there. `.cargo/config.toml` links the C runtime statically; keep it.

The voice changer's VST3 editor is a separate program:
`cargo build --release -p app_voice_changer --bin voice_vst3_editor`.

### Tests

Test the packages you change, one at a time: `cargo test -p <package>`. Most
tests need no game data. Tests that compare
against recorded goldens skip when `MK_PARITY_DIR` is unset; the goldens are
not distributed. Tests that read game files look in the folders from `.env`
and skip when the files are missing. Never commit game files.

## Contributing

Bug reports and pull requests are welcome on GitHub. This repository is
published from the maintainer's main tree, so a merged pull request is carried
over and comes back in the next published snapshot. If you use an AI coding
tool, point it at [AGENTS.md](AGENTS.md).

Where things live:

| Path | What |
|---|---|
| `crates/modkit_cli` | `modkit.exe`. Each family is a module in `src/commands/` (`esp/`, `nif/`, `data/` are folders) |
| `crates/modbox21` | `ModBox21.exe`; `src/registry.rs` lists every workspace |
| `crates/app_*` | one crate per workspace |
| `crates/mk_build` | mod scaffolding, build, pack and deploy behind `modkit mod` and the Mod Builder |
| `crates/mk_index` | archive extraction, the SWF shape library, the voice index |
| `crates/renderer`, `crates/mesh_workspace` | the 3D view and mesh editing shared by the workspaces |
| `crates/toolkit_shell_modding` | game paths, settings pages and the setup wizard on top of the shared app shell |
| `creation-lib-rs/` | the libraries: plugins, NIF, Havok, archives, DDS, Papyrus and the UI framework |
| `third_party/` | vendored crates with small changes, each with a `VENDORED.md` |
| `resource/` | icons and catalog schemas the programs read at run time |

A good pull request:

- fixes one thing, with a test that fails before the fix where a test is
  practical;
- runs `cargo test -p <package>` for each package it touches;
- keeps game files, your own paths and saves out of the diff;
- explains the case that was broken, with the command or file that shows it.

Fixes to the libraries (plugins, NIF, Havok, archives) belong in
[creation-lib-rs](https://github.com/Bryant-21/creation-lib-rs).

## Acknowledgements

- [NifSkope](https://github.com/fo76utils/nifskope) for NIF format reference
  work.
- [PyNifly](https://github.com/BadDogSkyrim/PyNifly) for NIF and collision
  reference material.
- [xEdit](https://github.com/TES5Edit/TES5Edit) for record definitions and
  inspection workflows.
- [Mutagen](https://github.com/Mutagen-Modding/Mutagen) and
  [Spriggit](https://github.com/Mutagen-Modding/Spriggit) for plugin tooling
  references and earlier authoring workflows.
- [fallout.wiki](https://fallout.wiki) and the Creation Kit and Papyrus wiki
  archives.
- [hkxpack](https://github.com/Dexesttp/hkxpack) for Havok HKX reference work.
- [DirectXTex](https://github.com/microsoft/DirectXTex) for DDS encode and
  decode.
- [dear-imgui-rs](https://github.com/Latias94/dear-imgui-rs) for the desktop UI
  and [wgpu](https://github.com/gfx-rs/wgpu) for rendering.
- [vtracer](https://github.com/visioncortex/vtracer) for the bitmap tracing in
  the SWF Editor's raster import.
- [CMUdict](https://github.com/cmusphinx/cmudict) (BSD-2-Clause), the
  pronouncing dictionary behind the `lipgen` crate's lip-sync generation.
- [FFmpeg](https://ffmpeg.org) (LGPL-2.1-or-later), whose WMA decoder the xWMA
  codec in `creation-lib-rs/crates/audio` is ported from (see
  `creation-lib-rs/THIRD_PARTY.md`).
- [clap](https://github.com/clap-rs/clap), the framework `modkit` is built on.
- The Fallout 4 and wider Bethesda modding communities for years of shared
  documentation, reverse engineering and examples.

## License

GPL-3.0, see `LICENSE`. Code in `creation-lib-rs/` and `third_party/` that came
from elsewhere keeps its own licence (see `creation-lib-rs/THIRD_PARTY.md` and
each `VENDORED.md`). Family:
[creation-lib-rs](https://github.com/Bryant-21/creation-lib-rs) and
[bacup](https://github.com/Bryant-21/bacup).
