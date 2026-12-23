"""Summary of a bench_all.sh result: median over the runs of each scenario's median (and min, max of those).
usage: python3 -I agg.py <result.tsv>"""
import sys, statistics, collections
rows = collections.OrderedDict()
for l in open(sys.argv[1]):
    if l.startswith('##') or not l.strip(): continue
    f = l.rstrip('\n').split('\t')
    d = dict(x.split('=', 1) for x in f[2:] if '=' in x)
    k = (f[1], d['size'], int(d['masks']), int(d['spots']), int(d['clarity']), d['step'])
    rows.setdefault(k, []).append((float(d['median_ms']), float(d['cold_ms'])))
out = {}
for k, v in rows.items():
    med = [x[0] for x in v]
    out[k] = (statistics.median(med), min(med), max(med), statistics.median([x[1] for x in v]), len(v))
for k, (m, lo, hi, cold, n) in out.items():
    print('%-16s %-10s m=%-3d s=%-3d c=%d %-7s median %7.1f  (min %7.1f max %7.1f) cold %7.1f n=%d' % (k[0], k[1], k[2], k[3], k[4], k[5], m, lo, hi, cold, n))
