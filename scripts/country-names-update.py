#!/usr/bin/env python3
"""Builds crates/library/data/countries.tsv: ISO codes and names of the countries, for telling that "Germany",
"Deutschland", "DE" and "DEU" are one country (`crates/library/src/countries.rs`).

Sources (see crates/library/data/README.md): Unicode CLDR (cldr-json: territory names, alpha-3 codes; Unicode License
V3) and the English country names of GeoNames as already contained in places.bin.zst (CC BY 4.0).

usage: country-names-update.py <directory with codeMappings.json and <language>.json (territories.json)> <places.bin.zst> <out.tsv>
"""
import json, re, struct, subprocess, sys, unicodedata
from pathlib import Path

LANGUAGES = ["en", "de", "fr", "es", "ja", "it", "pt", "nl", "da", "sv", "no", "fi", "pl", "cs"]


def key(s):
    return unicodedata.normalize("NFC", s.strip()).lower()


def geonames(path):
    raw = subprocess.run(["zstd", "-dc", str(path)], check=True, capture_output=True).stdout
    assert raw[:4] == b"GNP1"
    count, at, out = struct.unpack_from("<H", raw, 8)[0], 10, {}
    for _ in range(count):
        n = raw[at + 2]
        out[raw[at : at + 2].decode()] = raw[at + 3 : at + 3 + n].decode()
        at += 3 + n
    return out


def main():
    src, places, out = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
    english = geonames(places)
    codes = json.loads((src / "codeMappings.json").read_text())["supplemental"]["codeMappings"]
    alpha3 = {c: v["_alpha3"] for c, v in codes.items() if "_alpha3" in v}
    names = {c: [n] for c, n in english.items()}
    for lang in LANGUAGES:
        data = json.loads((src / f"{lang}.json").read_text())
        for code, name in next(iter(data["main"].values()))["localeDisplayNames"]["territories"].items():
            code = code.split("-alt-")[0]
            if re.fullmatch("[A-Z]{2}", code) and code in names:
                names[code].append(name)
    # a name of two countries proves nothing: left out for both. So does a short form that is another country's code
    # (Spanish "RU" is the United Kingdom), and "Congo" alone
    owner = {"congo": {"CD", "CG"}}
    for code in names:
        for c in [code, alpha3.get(code)]:
            if c:
                owner.setdefault(c.lower(), set()).add(code)
    for code, list_ in names.items():
        for n in list_:
            owner.setdefault(key(n), set()).add(code)
    for n, c in sorted(owner.items()):
        if len(c) > 1:
            print("ambiguous, left out:", n, sorted(c), file=sys.stderr)
    lines = []
    for code in sorted(names):
        seen, kept = set(), []
        for i, n in enumerate(names[code]):
            for v in [n, n.replace("’", "'")]:
                # the first name is the one shown, kept in any case
                if key(v) not in seen and (len(owner.get(key(v), {code})) == 1 or i == 0):
                    seen.add(key(v))
                    kept.append(v)
        lines.append("\t".join([code, alpha3.get(code, ""), "|".join(kept)]))
    head = "# ISO 3166-1 alpha-2, alpha-3, names (the first is shown). Built by scripts/country-names-update.py from Unicode CLDR and GeoNames; see README.md\n"
    out.write_text(head + "\n".join(lines) + "\n")
    print(len(lines), "countries,", out.stat().st_size, "bytes")


main()
