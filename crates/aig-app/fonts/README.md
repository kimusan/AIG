# Embedded fonts

Bundled as glyph fallbacks for symbols the egui built-in fonts lack
(arrows, geometric shapes, check marks, hourglass, fork, …).

## DejaVuSans.ttf

- Source: https://dejavu-fonts.github.io/
- License: Bitstream Vera / DejaVu Fonts license (free, redistribution and
  bundling permitted; the full license text is embedded in the font file).

## NotoSansSymbols2-Regular.ttf

- Source: https://github.com/googlefonts/noto-fonts (Noto Sans Symbols 2)
- License: SIL Open Font License 1.1 (redistribution and bundling
  permitted; the full license text is embedded in the font file).

## NotoSansKR-Regular.ttf

- Korean glyph fallback: Hangul syllables (U+AC00–D7A3), jamo
  (U+1100–11FF, U+3130–318F), CJK punctuation (U+3000–303F) and
  fullwidth forms (U+FF00–FFEF) — every glyph the KO strings table can
  use. Produced by subsetting the *Noto Sans CJK KR* face from
  `NotoSansCJK-Regular.ttc` (source:
  https://github.com/notofonts/noto-cjk) down to those ranges with
  fonttools; modern Korean UI text doesn't need the Hanja ranges, which
  keeps the bundle at ~1.9 MiB instead of ~13.
- License: SIL Open Font License 1.1 (redistribution and bundling
  permitted; the full license text is embedded in the font file).
