#!/usr/bin/env python3
"""Median per stage over the runs written by series.sh.
usage: summarize.py <out dir> <label>…"""
import sys, glob, re, statistics, collections
out, labels = sys.argv[1], sys.argv[2:]
def ms(v):
    m = re.match(r'([\d.]+)\s*(ms|s|µs)', v.strip())
    if not m: return None
    x = float(m.group(1)); return x * 1000 if m.group(2) == 's' else x / 1000 if m.group(2) == 'µs' else x
keys = ['open', 'first-preview', 'preview-stage', 'slider median', 'slider p95', 'exact-base', 'full-image', 'decode', 'pre-stages', 'offset', 'highlight', 'despeckle',
        'process tiles', 'KernelMap+Bilateral', 'blend', 'noise reduction', 'tile util %']
print('label\truns\t' + '\t'.join(keys))
for lab in labels:
    vals = collections.defaultdict(list)
    files = sorted(glob.glob(f'{out}/{lab}-*.txt'))
    for f in files:
        first = {}
        for line in open(f):
            p = line.rstrip('\n').split('\t')
            if p[0] == 'STAGE': first.setdefault(p[1], float(p[2]))
            if p[0] == 'SLIDER':
                f = dict(x.split(' ', 1) for x in p[1:])
                first.setdefault('slider median', float(f['median'])); first.setdefault('slider p95', float(f['p95']))
            # only the first SPP block (the exact base); the full image computes a second one
            if 'exact-base' in first: continue
            m = re.match(r'SPP load \+ decode file: (\S+)', line)
            if m: first.setdefault('decode', ms(m.group(1)))
            m = re.match(r'SPP (offset|highlight|despeckle): (\S+)', line)
            if m: first.setdefault(m.group(1), ms(m.group(2)))
            m = re.match(r'SPP   (process tiles|blend): ([\d.]+) ms', line)
            if m: first.setdefault(m.group(1), float(m.group(2)))
            m = re.match(r'\s+KernelMap\+Bilateral\s+([\d.]+) ms', line)
            if m: first.setdefault('KernelMap+Bilateral', float(m.group(1)))
            m = re.search(r'utilisation (\d+) %', line)
            if m: first.setdefault('tile util %', float(m.group(1)))
            m = re.match(r'SPP pre-stages total (\S+) · noise reduction (\S+)', line)
            if m: first.setdefault('pre-stages', ms(m.group(1))); first.setdefault('noise reduction', ms(m.group(2)))
        for k, v in first.items():
            if v is not None: vals[k].append(v)
    row = [f'{statistics.median(vals[k]):.0f}' if vals[k] else '–' for k in keys]
    print(f'{lab}\t{len(files)}\t' + '\t'.join(row))
