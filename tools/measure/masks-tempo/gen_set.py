#!/usr/bin/env python3
"""Generates a GRAINEO_SET_JSON file for the in-app mask measurement.
usage: gen_set.py <out.json> <masks> <spots> <clarity 0|1> [reps]
Steps: setup (t=4), then `reps` global steps (exposure), then `reps` mask steps (layer 0 exposure), 2.5 s apart."""
import json, math, random, sys

out, n, sp, clar = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
reps = int(sys.argv[5]) if len(sys.argv) > 5 else 5


def walk(count, start, seed):
    r = random.Random(seed)
    p, d, pts = list(start), r.random() * 6.283, []
    for _ in range(count):
        d += (r.random() - 0.5) * 0.8
        p = [min(0.95, max(0.05, p[0] + 0.004 * math.cos(d))), min(0.95, max(0.05, p[1] + 0.004 * math.sin(d)))]
        pts.append([round(p[0], 5), round(p[1], 5)])
    return pts


def mask(i):
    f = lambda k: ((i * 7 + k * 13) % 17) / 17.0
    k = i % 5
    if k == 0:
        return {"type": "brush", "points": walk(600, [0.25 + 0.5 * f(1), 0.3 + 0.4 * f(2)], i + 1), "radius": 0.03, "hardness": 0.5, "flow": 0.4}
    if k == 1:
        return {"type": "linear", "start": [0.5, 0.1 + 0.2 * f(1)], "end": [0.5, 0.6 + 0.3 * f(2)]}
    if k == 2 or k == 3:  # (no raster leaf in the app run: needs an analysis result)
        return {"type": "radial", "center": [0.3 + 0.4 * f(1), 0.3 + 0.4 * f(2)], "radii": [0.3, 0.2], "angle": 0.3, "feather": 0.6}
    return {"type": "combine", "operation": "intersect",
            "left": {"type": "radial", "center": [0.5, 0.5], "radii": [0.6, 0.45], "angle": 0.2, "feather": 0.7},
            "right": {"type": "luminance", "low": 0.0, "high": 0.6, "feather": 0.2}}


def doc(l0):
    layers = []
    for i in range(n):
        adj = {"exposure": 0.2 + 0.05 * (i % 4), "contrast": 0.1, "saturation": 0.1}
        if clar:
            adj["clarity"] = 0.3
        if i == 0:
            adj["exposure"] = l0
        layers.append({"mask": mask(i), "adjustments": adj})
    return {"version": 4, "layers": layers}


def spots():
    res = []
    for i in range(sp):
        cx, cy = 0.1 + 0.8 * ((i * 37 % 100) / 100), 0.1 + 0.8 * ((i * 53 % 100) / 100)
        res.append({"clone": False, "center": [cx, cy], "source": [min(0.95, cx + 0.06), cy], "radius": 0.012, "opacity": 1.0})
    return res


def patch(ev, l0):
    p = {"exposure": ev}
    if n:
        p["local"] = doc(l0)
    if sp:
        p["spots"] = spots()
    return p


steps, t = [], 4.0
steps.append({"at": t, "patch": patch(0.0, 0.2)})
for k in range(reps):
    t += 2.5
    steps.append({"at": t, "patch": patch(0.1 + 0.05 * (k % 2) + 0.02 * k, 0.2)})  # global
for k in range(reps):
    t += 2.5
    steps.append({"at": t, "patch": patch(0.1 + 0.02 * (reps - 1) + 0.0, 0.2 + 0.02 * (k + 1))})  # mask
json.dump(steps, open(out, "w"))
print(t + 3)
