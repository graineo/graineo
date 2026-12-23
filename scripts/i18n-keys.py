#!/usr/bin/env python3
"""Key list for locales/en-ui.tsv from the source code.

Usage:
  i18n-keys.py --list file       writes "number<TAB>key" (escaped) for all entries still missing
  i18n-keys.py --import numbers.tsv keys.txt   appends "number<TAB>English" lines as entries to en-ui.tsv
  i18n-keys.py --missing         counts missing entries (English)
  i18n-keys.py --languages       counts missing entries per language (en, ja, fr, es; exit 1 if any)
Keys: all tr(…)/trf!(…) texts, the texts of the engine (key(…)/text!(…)/Text::of(…)), all German texts in help.rs, shortcuts.rs and extension_texts.rs, and the raw texts at the
call sites of the translating helper functions in lr.rs/dialog.rs.
"""
import re, sys, pathlib
root = pathlib.Path(__file__).resolve().parents[1]
src = root / 'crates/app/src'
# texts of the computing core: keys marked with engine::text::key(…), text!(…) or Text::of(…)
engine_src = root / 'crates/engine/src'
LANGS = ['en', 'ja', 'fr', 'es']
tsv = root / 'crates/app/locales/en-ui.tsv'
LEX = r"//[^\n]*|/\*.*?\*/|(?:b?r(?P<h>\#*)\"(?P<raw>.*?)\"(?P=h))|(?:b?\"(?P<s>(?:\\.|[^\"\\])*)\")|'(?:\\u\{[0-9a-fA-F]+\}|\\.|[^\\'])'"
lex = re.compile(LEX, re.S)
def entesc(t):
    out = []; i = 0
    while i < len(t):
        c = t[i]
        if c != '\\': out.append(c); i += 1; continue
        n = t[i + 1]
        if n == 'n': out.append('\n'); i += 2
        elif n == 't': out.append('\t'); i += 2
        elif n in '"\\\'': out.append(n); i += 2
        elif n == 'u':
            m = re.match(r'\\u\{([0-9a-fA-F]+)\}', t[i:]); out.append(chr(int(m.group(1), 16))); i += m.end()
        elif n == '\n':
            i += 2
            while i < len(t) and t[i] in ' \t\n': i += 1
        else: out.append(n); i += 2
    return ''.join(out)
def mask(t): return t.replace('\\', '\\\\').replace('\n', '\\n').replace('\t', '\\t')
def unmask(t):
    out = []; i = 0
    while i < len(t):
        if t[i] == '\\' and i + 1 < len(t):
            out.append({'n': '\n', 't': '\t', '\\': '\\'}.get(t[i + 1], t[i + 1])); i += 2
        else: out.append(t[i]); i += 1
    return ''.join(out)
def tests(s):
    sp = []
    brace = re.compile(LEX + r'|[{};]', re.S)
    for m in re.finditer(r'#\[cfg\(test\)\]', s):
        d = 0
        for t in brace.finditer(s, m.end()):
            g = t.group()
            if len(g) != 1: continue
            if g == ';' and d == 0: sp.append((m.start(), t.end())); break
            if g == '{': d += 1
            elif g == '}':
                d -= 1
                if d == 0: sp.append((m.start(), t.end())); break
    return sp
def is_german(t):
    if len(re.findall(r'[A-Za-zÄÖÜäöüß]', t)) < 2: return False
    if re.fullmatch(r'[a-z0-9_.:/\-{}<>+*#%@\[\]|&!~]+', t): return False
    if t.startswith(('http', '/', '~', '.')): return False
    return True
def placeholders_only(t): return re.fullmatch(r'(\{[a-z0-9_:.]*\}|[\s·–—,.:;()/%|+\-×]|\d)*', t) is not None
# Zero-based arguments translated by the UI building blocks. Arrays contain translation keys.
TRANSLATING_CALLS = {
    'summary_row': (1,), 'token': (1,), 'segmented_locked': (2, 3),
    'card_row': (1,), 'folder_field': (2, 3),
    'notice_bar': (4,), 'CardHead::new': (1,),
    'ChoiceTile::new': (1, 2), 'ReceiptCol::new': (0,),
    # These accept already translated values or structured items; their constructors are handled above.
    'path_preview': (), 'group_card': (), 'side_value': (), 'choice_tiles': (), 'receipt': (),
}
CALL = re.compile(r'(?<![\w])(?:lr::)?(' + '|'.join(re.escape(n) for n in TRANSLATING_CALLS) + r')\s*\(')
# Building blocks of lr.rs that translate their argument themselves (`crate::tr` inside): buttons, tooltips, switches,
# headings, sliders. Their names are common words, so only calls written `lr::name(` count (inside lr.rs also the bare
# name). Zero-based argument positions.
LR_CALLS = {
    'main_button': (1,), 'main_button_min': (1,),
    'secondary_button': (2,), 'secondary_button_min': (2,), 'secondary_button_full': (2,), 'secondary_button_fit': (2,),
    'secondary_button_sized': (2,),
    'hover_tip': (2,), 'hover_tip_above': (2,), 'tip_key': (2,), 'with_shortcut': (0,), 'locked': (1,),
    'toggle': (2,), 'switch_label': (2,), 'switch_text': (2,), 'switch_with': (2,), 'icon_toggle': (2,),
    'subheading': (1,), 'subheading_with': (1,), 'subheading_switch': (1,), 'subheading_help': (1,), 'subheading_fold': (1,),
    'subheading_paint': (2,), 'subheading_paint_ex': (2,), 'subsection': (1,), 'caps': (1,), 'caps_spaced': (1,),
    'category_paint': (2,),
    'row_link': (1, 3), 'row_link_width': (1,), 'row_link_text': (0,),
    'size_slider': (4,), 'icon_button_hint': (3,), 'icon_button_sized': (3,), 'drawn_icon_button_at': (5,),
    'drawn_icon_button_tip': (6,), 'menu_item_why': (4,), 'menu_item_icon_why': (4,), 'kv_row_tip': (4,), 'kv_row_lines': (4,),
    'slider': (1,), 'slider_hint': (1,), 'slider_hint_switch': (1,), 'slider_plain': (1,), 'slider_plain_f32': (1,),
    'slider_plain_log_f32': (1,), 'slider_detents': (1,), 'slider_detents_hint': (1,), 'slider_gradient_multi': (1,),
    'path_field': (2,), 'value_field': (2,),
}
LR_NAMES = '|'.join(sorted((re.escape(n) for n in LR_CALLS), key=len, reverse=True))
LR_CALL = re.compile(r'\blr::(' + LR_NAMES + r')\s*\(')
LR_CALL_INSIDE = re.compile(r'(?<![\w:.])(?<!fn )(' + LR_NAMES + r')\s*\(')
# The response methods `.tip(ui, "…")` and `.tip_key(ui, "…", id)` (trait `lr::Tip`).
TIP_METHODS = {'tip': (1,), 'tip_key': (1,)}
TIP_METHOD = re.compile(r'\.(tip_key|tip)\s*\(')
TOKEN = re.compile(LEX + r'|[()\[\]{},]', re.S)

def helper_keys(s, spans, inside_lr=False):
    yield from calls_keys(s, spans, CALL, TRANSLATING_CALLS)
    # ids and other short codes at these positions are not texts
    for t in calls_keys(s, spans, LR_CALL_INSIDE if inside_lr else LR_CALL, LR_CALLS):
        if is_german(t): yield t
    for t in calls_keys(s, spans, TIP_METHOD, TIP_METHODS):
        if is_german(t): yield t

def calls_keys(s, spans, CALL, TRANSLATING_CALLS):
    # Walk tokens instead of splitting on commas in expressions, arrays, strings or closures.
    lexical = [m.span() for m in lex.finditer(s)]
    for call in CALL.finditer(s):
        if any(a <= call.start() < b for a, b in spans) or any(a <= call.start() < b for a, b in lexical): continue
        depth, arg, start = 0, 0, call.end()
        for tok in TOKEN.finditer(s, start):
            c = tok.group()
            if len(c) != 1: continue
            if c in '([{': depth += 1
            elif c in ')]}':
                if depth == 0:
                    end = tok.start()
                    if arg in TRANSLATING_CALLS[call.group(1)]:
                        yield from literal_args(s[start:end])
                    if call.group(1) == 'ChoiceTile::new':
                        chain = s[tok.end():].split('\n', 1)[0]
                        for method in re.finditer(r'\.(?:tip|locked)\s*\(\s*(?:Some\s*\(\s*)?("(?:\\.|[^"\\])*")', chain):
                            yield from literal_args(method.group(1))
                    break
                depth -= 1
            elif c == ',' and depth == 0:
                if arg in TRANSLATING_CALLS[call.group(1)]:
                    yield from literal_args(s[start:tok.start()])
                arg += 1
                start = tok.end()

def literal_args(arg):
    arg = arg.strip()
    # Direct literals and literals in literal arrays; do not extract IDs or nested expressions.
    if arg.startswith('&[') or arg.startswith('['):
        for match in lex.finditer(arg):
            if match.group('s') is not None: yield entesc(match.group('s'))
            elif match.group('raw') is not None: yield match.group('raw')
    else:
        match = lex.fullmatch(arg)
        if match and match.group('s') is not None: yield entesc(match.group('s'))
        elif match and match.group('raw') is not None: yield match.group('raw')

HELPER_FILES = {'help.rs', 'shortcuts.rs', 'extension_texts.rs'}
def source_keys():
    keys = {}
    for p in sorted(src.rglob('*.rs')) + sorted(engine_src.rglob('*.rs')):
        rel = p.relative_to(src if src in p.parents else engine_src).as_posix()
        if rel.startswith('i18n/') or p.name in ('ui_test.rs', 'prefs_i18n.rs'): continue
        s = p.read_text(); ts = tests(s)
        for t in helper_keys(s, ts, rel == 'lr.rs'):
            if re.search(r'[A-Za-zÄÖÜäöüß]', t) and not placeholders_only(t): keys.setdefault(t, rel)
        for m in lex.finditer(s):
            if not (m.group('s') is not None or m.group('raw') is not None): continue
            if any(x <= m.start() < y for x, y in ts): continue
            t = entesc(m.group('s')) if m.group('s') is not None else m.group('raw')
            before = s[max(0, m.start() - 24):m.start()]
            in_tr = re.search(r'(?:\btr|\btrf!|\btext!|\bkey|\bText::of)\s*\(\s*$', before) is not None
            # a single lower-case word looks like an id to is_german ("aktiv", "empfohlen", "installiert"); written in
            # tr(…)/trf!(…) it is a text all the same (key(…) and text!(…) of the engine also take ids)
            word_in_tr = re.search(r'(?:\btr|\btrf!)\s*\(\s*$', before) is not None and re.fullmatch(r'[a-zäöüß]{3,}', t) is not None
            if word_in_tr: keys.setdefault(t, rel)
            elif in_tr or (p.name in HELPER_FILES and is_german(t) and not placeholders_only(t)):
                if is_german(t) and not placeholders_only(t): keys.setdefault(t, rel)
    return keys
def existing(f=None):
    d = {}
    f = f or tsv
    if f.exists():
        for z in f.read_text().split('\n'):
            if not z or (z.startswith('#') and not z.startswith('##')) or '\t' not in z: continue
            k, v = z.split('\t', 1); d[unmask(k)] = unmask(v)
    return d
if __name__ == '__main__':
    a = sys.argv[1:]
    keys = source_keys(); have = existing()
    missing = [k for k in keys if k not in have]
    if a[:1] == ['--missing']:
        print(len(keys), 'keys,', len(missing), 'missing')
    elif a[:1] == ['--languages']:
        # missing keys per language (en, ja, fr, es); exit code 1 if any is missing
        bad = 0
        for lg in LANGS:
            h = existing(root / f'crates/app/locales/{lg}-ui.tsv')
            m = [k for k in keys if k not in h]
            bad += len(m)
            print(f'{lg}: {len(keys)} keys, {len(m)} missing')
            for k in m[:10]: print('   ', mask(k)[:90])
        sys.exit(1 if bad else 0)
    elif a[:1] == ['--list']:
        pathlib.Path(a[1]).write_text('\n'.join(f'{i}\t{mask(k)}' for i, k in enumerate(missing)) + '\n')
        print(len(missing), 'entries in', a[1])
    elif a[:1] == ['--import']:
        numbered = {}
        for z in pathlib.Path(a[1]).read_text().split('\n'):
            if '\t' in z: i, v = z.split('\t', 1); numbered[int(i)] = v
        key_lines = pathlib.Path(a[2]).read_text().split('\n')
        by_number = {int(z.split('\t', 1)[0]): unmask(z.split('\t', 1)[1]) for z in key_lines if '\t' in z}
        with tsv.open('a') as f:
            for i, v in numbered.items():
                if i in by_number and v.strip() and v != by_number[i]:
                    f.write(f'{mask(by_number[i])}\t{v}\n')
        print(len(numbered), 'imported')
