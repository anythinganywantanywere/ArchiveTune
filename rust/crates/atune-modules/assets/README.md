# assets/

Verbatim copies of the QuickJS host shims from upstream ArchiveTune
(`modules/src/main/assets/` in `~/workspace/clones/ArchiveTune`).
Do not edit them here; any change must come from the upstream files
and be re-copied, keeping the hashes below in sync.

- `module-host.js` — sha256
  `fc5bc37590f5f3baff86c6556ae701b4f8a748308a88d92c158746d717a1cbf2`
- `module-extension.js` — sha256
  `87550e8e797135af5fbc5a9eb24da5684b212251ffad80bc426c3819db8ac0c1`

Upstream is GPL-3.0 (Rukamori & contributors); these files keep that
licence and the original copyright notices. They are loaded with
`include_str!` by `src/runtime.rs`.
