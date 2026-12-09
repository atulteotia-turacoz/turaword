# libs: the libraries WordCraft builds from

WordCraft no longer fetches anything from another organisation's Git repositories. Every library it used
to take from GitHub is kept here and built by path. Crates from crates.io are still fetched by Cargo as usual.

## craft-libs/

Our own copy of the Craft libraries (formats, UI framework, PDF, proofing, printing and more). It is its own
Cargo workspace: build or test it from `libs/craft-libs`. WordCraft names its crates by path in the root
`Cargo.toml`.

- Taken from craft-libs commit `5299d8d97dc04648dff735d1bd6f60bd18f10b35`, plus three of our own changes on
  top: Fit Text (`w:fitText`) in craft-docx and craft-wordmodel; a drawing's own name and online video
  (`wp:docPr`); and F6 reaching a window's document beside its docked panes (craft-ui-contract).
- Its Git dependencies were changed to paths into `../third-party`.
- Licence: MIT OR Apache-2.0, `LICENSE-MIT`, `LICENSE-APACHE` and `NOTICE` in that folder. The crates in
  `craft-libs/vendor` keep their own licences and notices.

## third-party/

Copies of the crates that used to come from Git forks: egui 0.37.0 with eframe and its companions, winit 0.30.13,
the vectorcraft crates 0.18.0, winprint 0.2.1 and craft-winprint-gdi, indd, craft-ai-agents, and HarfBuzz's subsetter
(`harfbuzz/rust/harfbuzz-subset-sys` with the HarfBuzz C++ sources in `harfbuzz/src`).

- Each crate is the packaged form of the version the build had locked. Its manifest names other crates by
  version, and the `[patch.crates-io]` tables in the root `Cargo.toml` and in `craft-libs/Cargo.toml` point
  those names here.
- Each folder keeps its licence: MIT OR Apache-2.0 for most of them. The exceptions are winit (Apache-2.0,
  `LICENSE`), winprint (BSD-3-Clause, `LICENSE.md`) and HarfBuzz (Old MIT, `harfbuzz/COPYING`).
  `epaint_default_fonts` adds the font licences in its `fonts/` folder.

These licences let us change and ship the code. In return, each copy keeps its licence and copyright files,
and the app's notices must list them.
