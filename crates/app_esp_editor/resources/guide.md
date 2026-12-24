# ESP editor workflow

Launch `ModBox21.exe` (`start_toolkit.bat`) and open the ESP Editor.

Open a plugin or folder, expand a record group, and select a record. **Fields** offers schema-backed
values, named enum choices, flags, structured members and array rows. Field search also matches
member names. **Overrides** aligns versions in load order, highlights the winner, filters to
differences, and lets you navigate to a version. The toolbar's copy action asks for a destination.

The pinned **Search by** dropdown selects Editor ID, FormID, Name, Record type, or All indexed
fields. All indexed fields covers Editor ID, file FormID and type; **Name** searches FULL text on
a worker. FormID input accepts an optional `0x` prefix; displayed IDs omit it. **Record type** is a
full-width dropdown. **Sort records by** and **Descending** change display order while plugins
retain session priority. Group headings sort by their friendly labels.

**Overrides overview** provides status/scope/search filters, counts, progress, cancellation,
and separate **Winner** and **Source** navigation. **Analyze load order** reads record-type
inventory, then compares eight types per batch. The color legend explains green `[W]` winners,
red `[L]` overridden conflicts, yellow `[=]` identical overrides, gold `[O?]` unexamined inherited
overrides, purple `[P]` partial forms, and blue `[E]` unsaved changes. A conflict here means payload
bytes differ; inspect the aligned values for the meaningful differences.

Record rows/search use **file FormIDs**. Record details and row tooltips separately show the
containing plugin, original owner, file FormID, and projected session FormID. Plugin headings use
zero-based session slots (`00`, `FE:000`, or Starfield `FD:00`), while their tooltip labels the
one-based list position separately. Slots follow this editor's order; import the game's load order
before interpreting them as engine IDs. Header flags determine light/medium slots, not extensions.
An out-of-range light/medium object ID remains unresolved rather than being truncated. Owners
and slots remain unresolved until their metadata is available. Row IDs precede Editor IDs so
they stay visible in narrow panes.

A list position of 9 can correspond to slot `08`, so `089399CE` alone does not prove an ID bug.
Its high byte can instead index the containing file's master table and name a different owner.

The normal navigation, detail, comparison, edit and save paths do **not** serialize records to JSON.
Navigation uses native record summaries. Background detail jobs fetch only selected records through
`plugin_handle_record_subrecords`; schema dataclasses drive the widgets. Strict encoding sends
subrecord tuples back through `plugin_handle_set_record_subrecords`. JSON is optional in the
**Source JSON** tab and explicit export commands.
