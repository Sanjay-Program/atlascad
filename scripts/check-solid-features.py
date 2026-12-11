#!/usr/bin/env python3
"""Measure AtlasCAD's fillet, chamfer and shell solids with Open CASCADE.

This is deliberately **not** AtlasCAD's tessellator. It reads the exported STEP file with `OCP`
(pythonOCC / cadquery OCCT bindings), measures the exact volume and surface area of the solid OCCT
built from those faces, and compares them with values this script computes from arithmetic:

* a 20 mm cube with four vertical edges filleted at r = 2 mm. Two expectations are checked: the
  *ideal* circular fillet ``V = 8000 - (4 - pi) * r^2 * L`` and the *faceted* polygon AtlasCAD
  actually exports (chords are inscribed, so the real solid is slightly smaller). The ideal must
  agree within 0.1 %, the faceted polygon within 1e-6 relative. If either holds but not the other,
  either the writer or the profile is wrong, and the failure says which.
* the same cube with a 2 mm chamfer on four vertical edges, which is exact: 160 mm^3 removed.
* the same cube shelled with a 1 mm wall: a closed hollow, ``V = 8000 - 18^3`` and
  ``A = 6 * 20^2 + 6 * 18^2``.

Exit status is 2 when OCCT cannot be imported or cannot read a file, and 1 when a measurement or a
validity check fails.
"""

import math
import sys
from pathlib import Path

try:
    from OCP.BRepCheck import BRepCheck_Analyzer
    from OCP.BRepGProp import BRepGProp
    from OCP.GProp import GProp_GProps
    from OCP.IFSelect import IFSelect_RetDone
    from OCP.STEPControl import STEPControl_Reader
    from OCP.TopAbs import TopAbs_SOLID
    from OCP.TopExp import TopExp_Explorer
except ImportError:  # pragma: no cover - the dependency is the point of the script
    sys.stderr.write(
        "OCP is not installed. Install the independent reader with:\n"
        "  python3 -m venv target/occt-venv\n"
        "  target/occt-venv/bin/pip install cadquery-ocp\n"
        "then run this script with target/occt-venv/bin/python.\n"
    )
    raise SystemExit(2)

SIZE = 20.0
HEIGHT = 20.0
RADIUS = 2.0
CHAMFER = 2.0
WALL = 1.0
ARC_SEGMENTS = 64  # the kernel's DEFAULT_BLEND_ARC_SEGMENTS


def count(shape, kind):
    explorer = TopExp_Explorer(shape, kind)
    total = 0
    while explorer.More():
        total += 1
        explorer.Next()
    return total


def rounded_outline(radius, segments):
    """The counter-clockwise outline AtlasCAD builds for a filleted box, in Python.

    Corners run bottom-right, top-right, top-left, bottom-left; each arc contributes `segments`
    inscribed points. Written here rather than imported so a change to the Rust profile that is not
    a change to the documented geometry shows up as a mismatch.
    """
    x0 = y0 = 0.0
    x1 = y1 = SIZE
    corners = [
        ((x1 - radius, y0 + radius), 1.5 * math.pi),
        ((x1 - radius, y1 - radius), 0.0),
        ((x0 + radius, y1 - radius), 0.5 * math.pi),
        ((x0 + radius, y0 + radius), math.pi),
    ]
    step = (math.pi / 2.0) / segments
    points = []
    for (cx, cy), start in corners:
        for chord in range(segments):
            angle = start + step * chord
            points.append((cx + radius * math.cos(angle), cy + radius * math.sin(angle)))
    return points


def polygon(area_and_perimeter):
    points = area_and_perimeter
    twice_area = 0.0
    perimeter = 0.0
    for index, point in enumerate(points):
        nxt = points[(index + 1) % len(points)]
        twice_area += point[0] * nxt[1] - nxt[0] * point[1]
        perimeter += math.dist(point, nxt)
    return abs(twice_area) / 2.0, perimeter


def expectations():
    area, perimeter = polygon(rounded_outline(RADIUS, ARC_SEGMENTS))
    faceted_volume = area * HEIGHT
    ideal_volume = SIZE * SIZE * HEIGHT - (4.0 - math.pi) * RADIUS**2 * HEIGHT
    faceted_area = 2.0 * area + perimeter * HEIGHT
    ideal_area = (
        2.0 * (SIZE * SIZE - (4.0 - math.pi) * RADIUS**2)
        + (4.0 * SIZE - 8.0 * RADIUS + 2.0 * math.pi * RADIUS) * HEIGHT
    )

    # Each corner loses one 45° triangle with legs of CHAMFER, so four corners remove 2 * d^2.
    chamfer_area = SIZE * SIZE - 2.0 * CHAMFER**2
    chamfer_perimeter = 2.0 * (2.0 * SIZE) - 8.0 * CHAMFER + 4.0 * CHAMFER * math.sqrt(2.0)

    return {
        "filleted_box.stp": {
            "volume": faceted_volume,
            "volume_tolerance_relative": 1e-6,
            "ideal_volume": ideal_volume,
            "ideal_tolerance_relative": 1e-3,
            "area": faceted_area,
            "area_tolerance_relative": 1e-6,
            "ideal_area": ideal_area,
            "ideal_area_tolerance_relative": 1e-3,
        },
        "chamfered_box.stp": {
            "volume": chamfer_area * HEIGHT,
            "volume_tolerance_relative": 1e-6,
            "area": 2.0 * chamfer_area + chamfer_perimeter * HEIGHT,
            "area_tolerance_relative": 1e-6,
        },
        "shelled_box.stp": {
            "volume": SIZE**3 - (SIZE - 2.0 * WALL) ** 3,
            "volume_tolerance_relative": 1e-6,
            "area": 6.0 * SIZE**2 + 6.0 * (SIZE - 2.0 * WALL) ** 2,
            "area_tolerance_relative": 1e-6,
        },
    }


def measure(path):
    reader = STEPControl_Reader()
    status = reader.ReadFile(str(path))
    if status != IFSelect_RetDone:
        raise RuntimeError(f"OCCT could not read {path} (status {status})")
    reader.TransferRoots()
    shape = reader.OneShape()

    volume = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, volume)
    surface = GProp_GProps()
    BRepGProp.SurfaceProperties_s(shape, surface)
    return {
        "volume_mm3": volume.Mass(),
        "area_mm2": surface.Mass(),
        "solids": count(shape, TopAbs_SOLID),
        "valid": bool(BRepCheck_Analyzer(shape).IsValid()),
    }


def check(name, actual, expected, tolerance_relative):
    if abs(actual - expected) <= tolerance_relative * abs(expected):
        return True
    sys.stderr.write(
        f"{name}: expected {expected:.6f}, OCCT measured {actual:.6f} "
        f"({abs(actual - expected):.6f} off, limit {tolerance_relative * abs(expected):.6f})\n"
    )
    return False


def main(argv):
    directory = Path(argv[0]) if argv else Path("target/feature-fixtures")
    wanted = expectations()
    failed = False
    for name, expected in wanted.items():
        path = directory / name
        if not path.exists():
            sys.stderr.write(f"{path} is missing; run the feature_fixtures example first\n")
            failed = True
            continue
        try:
            actual = measure(path)
        except Exception as error:  # noqa: BLE001 - report the reader's own message
            sys.stderr.write(f"{path}: {error}\n")
            failed = True
            continue
        if actual["solids"] != 1 or not actual["valid"]:
            sys.stderr.write(f"{path}: OCCT did not find one valid closed solid\n")
            failed = True
        ok = check(f"{name} volume", actual["volume_mm3"], expected["volume"],
                   expected["volume_tolerance_relative"])
        ok &= check(f"{name} surface area", actual["area_mm2"], expected["area"],
                    expected["area_tolerance_relative"])
        if "ideal_volume" in expected:
            ok &= check(
                f"{name} volume against the ideal circular fillet",
                actual["volume_mm3"],
                expected["ideal_volume"],
                expected["ideal_tolerance_relative"],
            )
            ok &= check(
                f"{name} surface area against the ideal circular fillet",
                actual["area_mm2"],
                expected["ideal_area"],
                expected["ideal_area_tolerance_relative"],
            )
        status = "ok" if ok else "MISMATCH"
        print(
            f"{name}: {actual['solids']} solid(s), volume {actual['volume_mm3']:.6f} mm^3, "
            f"area {actual['area_mm2']:.6f} mm^2, valid={actual['valid']} [{status}]"
        )
        if not ok:
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
