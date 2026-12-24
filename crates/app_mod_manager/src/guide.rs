use toolkit_shell::user_guide::UserGuide;

const BODY: &str = r#"
Library and Settings are the main destinations. First choose a game installation and
separate manager library, then Create instance. Detection runs on explicit request.
The local profile and executables let you install/organize without MO2. To import an
existing instance optionally, use Add mod > Import MO2 instance. All detected
profiles become local metadata referencing the original mod folders. Import does not
copy, move or hash payloads. Ordinary local root links are resolved safely; missing,
network or unsafe roots require review. Unlisted mods join each profile disabled; MO2
overwrite is excluded from import and scanning. Unmanaged/game entries stay outside
managed rows and counts. Repeat import preserves local edits and removed profiles.

Profiles sit above the expandable mod tree. Create or clone a profile, delete only
a named local profile, or restore it from Removed profiles even after restart.
Original MO2 profiles and shared mods stay intact. Search reveals matching descendants.
Groups like Visual/Textures organize the display; higher priority wins file conflicts.
Display sorting preserves priority. The following are default bindings; Settings > Configure
shortcuts can change or disable manager commands. Up/Down select, Left/Right collapse/expand groups,
Space toggles enabled state, and Enter selects. A-Z cycles visible matching mod names;
Ctrl+Up/Down moves the selected set one priority position and Ctrl+Enter opens its folder.
Double-click shows Mod info; Ctrl+double-click opens the folder. Tags and notes belong to the shared mod.
File icons populate automatically from background loose-file and applicable archive scans.
Partial/unavailable inventories remain qualified; F5 requests a fresh scan.
A Nexus version difference does not prove a newer update;
account actions report confirmed or unconfirmed results. Settings manages local categories;
assignment/descendant rename updates shared mods across local profiles. The Archives pane can explicitly index member inventories,
container overrides and candidate overlaps with a persistent local cache. Activation
and member order are profile previews, with engine precedence still unverified.
Ctrl/Shift select multiple mods; drag changes priority/group and Ctrl+Z undoes local
entry organization. Settings controls font/row density, visible mod metadata, column order/widths
and command bindings. Drag header edges to resize and drag headers to reorder. Custom columns
scroll horizontally. Source metadata notices persist across restarts; review fields explicitly
or dismiss a notice. First observation establishes the baseline, and large libraries rotate
bounded batches while the selected referenced mod is prioritized.
The toolbar exposes Install, Add mod, Refresh files, Undo and Actions. Right-click a mod
to create an empty mod folder below it. Ctrl+F focuses
mod search, Ctrl+P opens profile actions, Ctrl+E edits executables, Ctrl+S opens Settings,
Ctrl+M chooses an archive and F5 refreshes local file/archive conflicts. Typing fields
keep their input. Escape closes a manager workflow and cancels its running worker.

The launcher selects configured executables. Launch options > Edit executables opens a draft
list/form for title, path, arguments, working directory, mode, Steam ID and hidden state.
Order and default selection are local; Save commits the draft and Cancel discards it.
An ordinary selected F4SE loader uses its containing validated FO4 installation even when
the previous game selection differs. A staged loader uses its explicit target association.
Run prepares a review; Cancel starts nothing. Direct mode uses the normal filesystem
without our selected mods. The initial modded backend supports x64 Fallout4.exe/F4SE
on Windows 10+, using this project's native virtual filespace. Referenced sources
stay in place; first writes copy only the affected file into owned output.
Steam must already be running. Other games, x86 runtimes, editors/generators, automatic
Steam bootstrap and onefile packaging are not supported by this modded adapter.
Private onedir startup/close/helper checks pass; latest packaged pixel capture is unavailable.
Real game, third-party tool and clean-machine validation remain open.

Modded launch maps local enabled/order state in place and uses local plugin/order
snapshots. The Plugins pane inventories providers and inspects headers through modkit.
Plugin changes save automatically once dependency/core/master ordering checks pass;
changed providers/order block launch until reviewed again. Local locked order retains absent
names; free plugins shift around anchored occupied slots. Owned plugin file opens a separate
inactive FO4 rename/ghost/master-flag review with single-file recovery and guarded Undo.
References remain read-only.
All FO4 INIs use local files; missing snapshots require acknowledgement of minimal
settings. Saves use a distinct virtual path; new Data output uses the local runtime
overwrite, which takes precedence on later runs. Direct source writes are refused.
Managed deletion/rename, whiteouts and ordinary atomic saves use owned output and rollback.
Hardlinks and unsupported intercepted operations fail explicitly. This runtime is not a
hostile-code sandbox; direct syscalls, unhooked brokers and loader-time changes are unverified.
Disposable native fixtures cover the bounded read/write/mutation/mapped-view/child contract;
see NATIVE_API_MATRIX.md for exact classes, flags, limits and unsupported combinations.
UI close leaves the helper/game running; helper failure terminates its supervised
game tree. Persisted sessions block library changes until recorded processes exit.
Cancel applies before process creation. Tests used generated files only;
a real game launch has not been tested.

Mods > Install package accepts ZIP/7z/RAR or unpacked folders. 7z/RAR require an existing
supported 7-Zip/NanaZip decoder. Declarative FOMOD formats 1-5 support all five group
types, nested dependencies, flags, dynamic types, required/conditional files, folder
rules and priority. Unknown constructs fail explicitly. Module/option artwork has a bounded
worker preview and optional package information is displayed. Executable installer scripts
are unsupported. Bounded FO4 archive and requested game/matching F4SE context are discovered
read-only; unknown states need explicit input. Missing sources can bind to same-package
payloads. Review the plan after any change. Owned reinstall, uninstall
and restore retain backups and recover interrupted transactions. Recovery can permanently
delete one reviewed backup with explicit acknowledgement; installed mods stay intact.
Profile recipes export organization/configuration metadata and require explicit mod mapping
in another library. No payloads or executable commands are imported by that format.
Stage profile export
creates a separate combined folder; it never deploys to a game or edits Plugins.txt.
INI/plugin/order snapshots remain local metadata. Profile configuration can edit an
owned INI baseline with a previous-value backup and stale-editor guard. Destination review
can rename/relocate/exclude or explicitly include additional package sources. Owned file
and parent-folder hide/unhide retain a complete backup and recheck the reviewed contents.
Saves lists owned runtime saves and bounded FO4 display headers. Save locations also reads
an explicitly selected local source/global folder or this profile's MO2 source save folder;
it never scans Documents automatically. Default global FO4 saves explicitly resolves the Windows
Documents location and reads the default save folder; customized locations use Browse. Copy / back up save
reviews SHA-256 and copies a save/companion pair to another local profile or a new owned
backup without overwriting existing files. Source pairs can be imported into this local
profile; Save backups restores reviewed pairs into owned local profiles. Sources/backups
remain intact. Reviewed permanent deletion can remove one owned retained save/overwrite bundle
with acknowledgement and guarded interruption recovery. Body/companion compatibility remains unverified.

Nexus uses a session key, explicit download review and opt-in bounded version checks.
Imported download metadata retains references to original archives. Downloads opens those
references directly for installer review without copying the archive. Completed downloads require
an explicit new-mod or existing-owned-mod choice; original references cannot be overwritten.
Caches, saves, credentials and MO2 plugins are excluded. The persistent owned queue verifies range/ETag/hash checkpoints
and resumes/finalizes after restart. No live Nexus account/download test has been performed.
See ui/mod_manager/README.md and PARITY_REVIEW.md for tested scope and remaining gaps.
The original backend uses BSD-licensed MinHook; its notices ship with the runtime.
"#;

pub fn guide() -> UserGuide {
    UserGuide::from_body("Modlist Manager", "mod_manager", BODY).expect("guide text is not blank")
}
