#!/usr/bin/env python3
"""Self and inclusive time per function from a wasmtime guest profile (Firefox profiler format).
usage: profile-top.py <profile.json> [<n>] [<substring to restrict samples to stacks containing it>]"""
import json, sys, collections
p = json.load(open(sys.argv[1]))
n = int(sys.argv[2]) if len(sys.argv) > 2 else 30
within = sys.argv[3] if len(sys.argv) > 3 else None
selfc, incl = collections.Counter(), collections.Counter()
total = 0
for t in p['threads']:
    strings = t.get('stringArray') or t['stringTable']
    ft, st, samples = t['frameTable'], t['stackTable'], t['samples']
    fs = ft['schema'] if 'schema' in ft else None
    def col(table, name):
        if 'schema' in table:
            i = table['schema'][name]
            return [r[i] for r in table['data']]
        return table[name]
    funcs = t.get('funcTable')
    frame_func = col(ft, 'func')
    func_name = col(funcs, 'name')
    st_prefix, st_frame = col(st, 'prefix'), col(st, 'frame')
    sm_stack = col(samples, 'stack')
    def name(fr):
        return strings[func_name[frame_func[fr]]]
    cache = {}
    def chain(s):
        if s in cache: return cache[s]
        out = []
        while s is not None:
            out.append(name(st_frame[s])); s = st_prefix[s]
        cache[s] = out
        return out
    for s in sm_stack:
        if s is None: continue
        c = chain(s)
        if within and not any(within in f for f in c): continue
        total += 1
        selfc[c[0]] += 1
        for f in set(c): incl[f] += 1
print(f'samples {total}')
print('--- self')
for f, k in selfc.most_common(n): print(f'{100*k/total:5.1f} %  {f[:150]}')
print('--- inclusive')
for f, k in incl.most_common(n): print(f'{100*k/total:5.1f} %  {f[:150]}')
