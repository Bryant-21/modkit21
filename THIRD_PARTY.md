# Third-party components

modkit21 is GPL-3.0 (see `LICENSE`). It builds on [creation-lib-rs](https://github.com/Bryant-21/creation-lib-rs),
whose `THIRD_PARTY.md` lists the components inside that library. The components below are in this repository
and keep their own licenses.

## Bundled in this repository

| Files | Component | License | Notice |
|---|---|---|---|
| `crates/lipgen/data/cmudict.dict.gz` | The CMU Pronouncing Dictionary, Copyright (C) 1993-2015 Carnegie Mellon University | BSD-2-Clause | `crates/lipgen/data/CMUDICT_LICENSE` |
| `crates/renderer/shaders/sf_pbr_lut.frag`, `crates/renderer/src/ibl.rs` (`generate_sf_pbr_lut`) | Starfield PBR lookup table, matching fo76utils `pbr_lut.cpp` as NifSkope uses it, Copyright (c) 2021-2025 fo76utils | MIT | `LICENSE-fo76utils.txt` |
| `third_party/dear-imgui-cte`, `third_party/dear-imgui-cte-sys` | dear-imgui-cte bindings | MIT or Apache-2.0 | `LICENSE-MIT`, `LICENSE-APACHE` in each folder |
| `third_party/dear-imgui-cte-sys/third-party/cimCTE/ImGuiColorTextEdit` | ImGuiColorTextEdit, Copyright (c) 2024-2026 Johan A. Goossens | MIT | its `LICENSE` |
| `third_party/dear-imgui-cte-sys/third-party/cimCTE/ImGuiColorTextEdit/dtl.h` | Diff Template Library, Copyright (c) 2015 Tatsuhiko Kubo | BSD-3-Clause | file header |
| `third_party/dear-imgui-cte-sys/third-party/cimCTE/cimCTE.{cpp,h}` | cimCTE, the C interface to ImGuiColorTextEdit (cimgui project) | No license file at the pinned revision; README kept as it is | `third-party/README.md` |
| `third_party/opus-decoder` | opus-decoder 0.1.1 (a Rust port of libopus), with a cached DFT (see its `VENDORED.md`) | MIT or Apache-2.0 | its `Cargo.toml`; `third_party/dear-imgui-cte/LICENSE-APACHE` has the Apache-2.0 text |

## Fetched at build time (not in this repository)

Cargo downloads creation-lib-rs and the crates.io dependencies pinned in `Cargo.lock`; their licenses apply
to the built binaries. Run `cargo metadata --format-version 1` for the full list with each crate's license.

## Not included

No game files, game executables or Bethesda tools: Fallout, Skyrim, Starfield and the Creation Kit are not
part of this project. lipgen's word list and alignment model are tables computed from Fallout 4's lip files,
not the files themselves.
