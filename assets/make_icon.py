"""Genera assets/clipper.ico (solo biblioteca estandar).

Placa oscura redondeada con una flecha de repeticion y un triangulo de play en el verde de
acento de la app. Se dibuja con funciones de distancia (SDF) para tener bordes suavizados en
todos los tamaños; cada tamaño va como PNG dentro del .ico (Windows Vista+).

Uso: python -I assets/make_icon.py [preview.png]
"""
import math
import os
import struct
import sys
import zlib

SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]

PLATE_TOP = (0x26, 0x26, 0x2F)
PLATE_BOTTOM = (0x15, 0x15, 0x1A)
GREEN = (0x78, 0xC8, 0x50)


def sd_round_box(px, py, cx, cy, hw, hh, r):
    qx = abs(px - cx) - hw + r
    qy = abs(py - cy) - hh + r
    out = math.hypot(max(qx, 0.0), max(qy, 0.0))
    return out + min(max(qx, qy), 0.0) - r


def sd_segment(px, py, ax, ay, bx, by):
    pax, pay, bax, bay = px - ax, py - ay, bx - ax, by - ay
    h = max(0.0, min(1.0, (pax * bax + pay * bay) / (bax * bax + bay * bay)))
    return math.hypot(pax - bax * h, pay - bay * h)


def sd_triangle(px, py, pts):
    """Distancia con signo a un triangulo (negativa adentro)."""
    d = min(sd_segment(px, py, *pts[i], *pts[(i + 1) % 3]) for i in range(3))
    # Signo: adentro si esta del mismo lado de las tres aristas.
    s = []
    for i in range(3):
        (ax, ay), (bx, by) = pts[i], pts[(i + 1) % 3]
        s.append((bx - ax) * (py - ay) - (by - ay) * (px - ax))
    inside = all(v >= 0 for v in s) or all(v <= 0 for v in s)
    return -d if inside else d


def sd_arc(px, py, cx, cy, r, a0, a1, half_w):
    """Arco de circunferencia con puntas redondeadas entre los angulos a0..a1 (rad, y hacia arriba)."""
    dx, dy = px - cx, cy - py  # y hacia arriba
    ang = math.atan2(dy, dx)
    # Normaliza el angulo al rango [a0, a0 + 2pi).
    while ang < a0:
        ang += 2 * math.pi
    while ang >= a0 + 2 * math.pi:
        ang -= 2 * math.pi
    if ang <= a1:
        return abs(math.hypot(dx, dy) - r) - half_w
    ends = []
    for a in (a0, a1):
        ex, ey = cx + r * math.cos(a), cy - r * math.sin(a)
        ends.append(math.hypot(px - ex, py - ey))
    return min(ends) - half_w


def over(dst, color, alpha):
    """Composicion 'over' con alfa no premultiplicado."""
    r, g, b, a = dst
    if alpha <= 0:
        return dst
    out_a = alpha + a * (1 - alpha)
    mixc = lambda c, d: (c * alpha + d * a * (1 - alpha)) / out_a
    return (mixc(color[0], r), mixc(color[1], g), mixc(color[2], b), out_a)


def render(size):
    px_unit = 1.0 / size
    # En tamaños chicos se engrosan los trazos para que no se pierdan.
    stroke = max(0.085, 1.5 * px_unit)
    small = size <= 20
    # En 16/20 px se agranda todo un poco: el triangulo se empastaba y la placa comia espacio.
    cx, cy, ring_r = 0.5, 0.5, (0.315 if small else 0.29)
    a0 = math.radians(100)  # el arco empieza arriba a la izquierda...
    a1 = math.radians(400)  # ...y termina arriba a la derecha (hueco de 60 grados)
    # Punta de flecha al final del arco, apuntando en el sentido de giro (antihorario).
    ex, ey = cx + ring_r * math.cos(a1), cy - ring_r * math.sin(a1)
    tx, ty = -math.sin(a1), -math.cos(a1)  # tangente (y hacia abajo)
    nx, ny = math.cos(a1), -math.sin(a1)  # normal radial
    head_w, head_l = max(0.125, 3.2 * px_unit), max(0.15, 3.4 * px_unit)
    head = [
        (ex + nx * head_w, ey + ny * head_w),
        (ex - nx * head_w, ey - ny * head_w),
        (ex + tx * head_l, ey + ty * head_l),
    ]
    play = [(0.41, 0.335), (0.41, 0.665), (0.70, 0.5)] if small else [(0.435, 0.375), (0.435, 0.625), (0.645, 0.5)]
    plate_half = 0.49 if small else 0.47
    pixels = []
    for j in range(size):
        row = []
        for i in range(size):
            x, y = (i + 0.5) * px_unit, (j + 0.5) * px_unit
            c = (0.0, 0.0, 0.0, 0.0)
            d = sd_round_box(x, y, 0.5, 0.5, plate_half, plate_half, 0.22)
            cov = max(0.0, min(1.0, 0.5 - d * size))
            t = y
            plate = tuple(PLATE_TOP[k] + (PLATE_BOTTOM[k] - PLATE_TOP[k]) * t for k in range(3))
            c = over(c, plate, cov)
            d = min(sd_arc(x, y, cx, cy, ring_r, a0, a1, stroke / 2), sd_triangle(x, y, head), sd_triangle(x, y, play))
            cov = max(0.0, min(1.0, 0.5 - d * size))
            c = over(c, GREEN, cov)
            row.append(c)
        pixels.append(row)
    return pixels


def png(pixels):
    h, w = len(pixels), len(pixels[0])
    raw = bytearray()
    for row in pixels:
        raw.append(0)
        for r, g, b, a in row:
            raw += bytes((round(r), round(g), round(b), round(a * 255)))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    images = [(s, png(render(s))) for s in SIZES]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, data = b"", b""
    for s, img in images:
        dim = 0 if s >= 256 else s
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(img), offset + len(data))
        data += img
    with open(os.path.join(here, "clipper.ico"), "wb") as f:
        f.write(header + entries + data)
    print("clipper.ico:", ", ".join(str(s) for s in SIZES))
    if len(sys.argv) > 1:
        # Vista previa: el PNG de 256 px.
        with open(sys.argv[1], "wb") as f:
            f.write(images[-1][1])


if __name__ == "__main__":
    main()
