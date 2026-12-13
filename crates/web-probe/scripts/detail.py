#!/usr/bin/env python3
"""Detail comparison of two web-probe outputs (16-bit PPM, sRGB): edge sharpness and noise of b against a.

Prints (b relative to a, in %):
- gradient energy of the luminance (mean of gx² + gy², central differences) over the whole image,
- the same in the 10 % of 64×64 tiles with the most detail (edges, micro detail),
- noise in flat areas: standard deviation of the luminance high-pass (minus its 5×5 mean) in the 5 % of tiles with
  the least gradient energy in a (the same tiles in b).
Optionally writes 100 % crops side by side (a | b | difference ×8) as PNG for looking at them.

usage: detail.py <a.ppm> <b.ppm> [<crop dir> <label> <x,y> …]   (needs numpy and Pillow)"""
import sys
import numpy as np


def read_ppm(path):
    with open(path, 'rb') as f:
        data = f.read()
    parts, pos = [], 0
    while len(parts) < 4:
        while data[pos:pos + 1].isspace():
            pos += 1
        if data[pos:pos + 1] == b'#':
            pos = data.index(b'\n', pos)
            continue
        end = pos
        while not data[end:end + 1].isspace():
            end += 1
        parts.append(data[pos:end]); pos = end
    pos += 1
    w, h, maxval = int(parts[1]), int(parts[2]), int(parts[3])
    dt = '>u2' if maxval > 255 else 'u1'
    img = np.frombuffer(data, dtype=dt, count=w * h * 3, offset=pos).reshape(h, w, 3).astype(np.float64)
    return img / maxval


def luma(img):
    return img[..., 0] * 0.2126 + img[..., 1] * 0.7152 + img[..., 2] * 0.0722


def grad_energy(y):
    gx = (y[1:-1, 2:] - y[1:-1, :-2]) * 0.5
    gy = (y[2:, 1:-1] - y[:-2, 1:-1]) * 0.5
    return gx * gx + gy * gy


def box(y, r):
    c = np.cumsum(np.cumsum(np.pad(y, ((r + 1, r), (r + 1, r)), mode='edge'), 0), 1)
    k = 2 * r + 1
    return (c[k:, k:] - c[:-k, k:] - c[k:, :-k] + c[:-k, :-k]) / (k * k)


def tiles(m, t=64):
    h, w = (m.shape[0] // t) * t, (m.shape[1] // t) * t
    return m[:h, :w].reshape(h // t, t, w // t, t).swapaxes(1, 2).reshape(-1, t * t)


def main():
    a, b = read_ppm(sys.argv[1]), read_ppm(sys.argv[2])
    ya, yb = luma(a), luma(b)
    ga, gb = grad_energy(ya), grad_energy(yb)
    ta, tb = tiles(ga), tiles(gb)
    ea, eb = ta.mean(1), tb.mean(1)
    order = np.argsort(ea)
    detail = order[-max(1, len(order) // 10):]
    flat = order[:max(1, len(order) // 20)]
    ha, hb = tiles((ya - box(ya, 2))[1:-1, 1:-1]), tiles((yb - box(yb, 2))[1:-1, 1:-1])
    na, nb = ha[flat].std(1).mean(), hb[flat].std(1).mean()
    pct = lambda x, y: 100.0 * (y / x - 1.0)
    print(f'DETAIL\tgradient energy {pct(ga.mean(), gb.mean()):+.2f} %\tin detailed tiles '
          f'{pct(ta[detail].mean(), tb[detail].mean()):+.2f} %\tflat-area noise {pct(na, nb):+.2f} %'
          f'\t(noise a {na * 65535:.1f} b {nb * 65535:.1f} codes)')
    if len(sys.argv) > 3:
        from PIL import Image
        out, label = sys.argv[3], sys.argv[4]
        for spec in sys.argv[5:]:
            x, y = map(int, spec.split(','))
            ca, cb = a[y:y + 256, x:x + 256], b[y:y + 256, x:x + 256]
            d = np.clip(0.5 + (cb - ca) * 8, 0, 1)
            strip = np.concatenate([ca, np.ones((ca.shape[0], 4, 3)), cb, np.ones((ca.shape[0], 4, 3)), d], 1)
            Image.fromarray((strip * 255 + 0.5).astype(np.uint8)).save(f'{out}/{label}-{x}-{y}.png')


main()
