# Pinned second-font regression fixture

Unmodified `CaskaydiaCoveNerdFont-Regular.ttf` from Nerd Fonts **v3.4.0**:
SHA-256 `701d7ec08f58f07251c1758361c5d1ab57ba0a867dd378cbb0fa52e1d2beccad`.

Downloaded from the [pinned upstream package](https://github.com/ryanoasis/nerd-fonts/tree/v3.4.0/patched-fonts/CascadiaCode)
on 18 October 2026 with its `LICENSE` and the release's root license notice
(`NERD-FONTS-LICENSE`). Both notices remain alongside the unchanged font bytes.
This fixture has the same hash as the formerly system-installed font required by
the literal text-placement regression. It is test data, not an added product font.

The test explicitly injects a two-face registry (bundled Lato and this face) into
an offline session. It does not install fonts, mutate HOME, or rely on Fontconfig
discovery. Existing literal placement, font identity, and undo/redo assertions
remain unchanged.
