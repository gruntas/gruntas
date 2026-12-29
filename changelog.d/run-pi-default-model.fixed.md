- **New Claude sessions start on Claude Opus 5.6, and `gruntas run pi`
  follows your `defaultModel`.** pi always started on the model built into
  gruntas, whatever `~/.gruntas/config.json` said. It now starts on
  `defaultModel` when that is a Claude model, and on Opus 5.6 otherwise. A
  `defaultModel` you already have is left as it is.
