-- Page-view counters of the browser version (worker.js, views.mjs). Counters only: one row per combination of the
-- fields below, n = number of page views. Nothing about a single visitor is stored: no IP address, no User-Agent,
-- no full URL, no referrer URL, no identifier, no time of day (day = UTC date).
CREATE TABLE IF NOT EXISTS views (
  day     TEXT    NOT NULL,   -- UTC date, YYYY-MM-DD
  host    TEXT    NOT NULL,   -- graineo.app, preview.graineo.app, ...
  path    TEXT    NOT NULL,   -- normalised page (/, /hilfe/erster-start, /app/), '(other)' for everything else
  country TEXT    NOT NULL,   -- two letters, '??' when unknown
  device  TEXT    NOT NULL,   -- mobile | tablet | desktop
  source  TEXT    NOT NULL,   -- direct | same-site | other-site | search[:name] | social[:name]
  lang    TEXT    NOT NULL,   -- de | en | fr | es | ja | other
  n       INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (day, host, path, country, device, source, lang)
) WITHOUT ROWID;
