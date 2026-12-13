# Spell-check dictionaries

- `en_US.aff`, `en_US.dic`: the SCOWL-derived en_US Hunspell dictionary
  (size 60, 2020.12.07), from <https://github.com/wooorm/dictionaries>.
  Licence and copyright notices: `LICENSE-SCOWL.txt` (permissive; keep it
  with the files).
- `code-words.dic`: rim's own list of programmer words missing from en_US.
  Add to it when a common word keeps getting flagged; users' own words go
  in `~/.config/rim/words.txt` (`zg`).

All three are compiled into the binary (`src/spell.rs`).
