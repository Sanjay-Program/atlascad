#!/usr/bin/env python3
"""Read AtlasCAD STEP files with Open CASCADE and report what a foreign reader sees.

This is deliberately **not** AtlasCAD's parser. It uses `OCP` (the pythonOCC/cadquery OCCT
bindings) to read the file, count faces, measure the exact volume with `BRepGProp`, and check
that the shape is a valid closed solid. A file that only carries triangles would come back with a
face count of one per triangle; an analytic file comes back with the kernel's real faces.

Usage:
    python3 scripts/check-step-occt.py FILE.stp [FILE.stp ...] [--expect-faces N] [--expect-volume V]

Exit status is 2 when the reader cannot load the file or finds an invalid shape, and 1 when a
supplied expectation does not hold. With `--json` the measurements go to stdout as one object per
file, so a test harness can parse them instead of matching prose.
"""

import json
import sys

try:
    from OCP.BRep import BRep_Tool
    from OCP.BRepGProp import BRepGProp
    from OCP.BRepCheck import BRepCheck_Analyzer
    from OCP.GProp import GProp_GProps
    from OCP.IFSelect import IFSelect_RetDone
    from OCP.STEPControl import STEPControl_Reader
    from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopoDS import TopoDS
except ImportError:  # pragma: no cover - the dependency is the point of the script
    sys.stderr.write(
        "OCP is not installed. Install the independent reader with:\n"
        "  python3 -m venv target/occt-venv\n"
        "  target/occt-venv/bin/pip install cadquery-ocp\n"
        "then run this script with target/occt-venv/bin/python.\n"
    )
    raise SystemExit(2)


def count(shape, kind):
    explorer = TopExp_Explorer(shape, kind)
    total = 0
    while explorer.More():
        total += 1
        explorer.Next()
    return total


def measure(path):
    reader = STEPControl_Reader()
    status = reader.ReadFile(path)
    if status != IFSelect_RetDone:
        raise RuntimeError(f"OCCT could not read {path} (status {status})")
    reader.TransferRoots()
    shape = reader.OneShape()

    props = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, props)
    faces = count(shape, TopAbs_FACE)
    solids = count(shape, TopAbs_SOLID)
    valid = BRepCheck_Analyzer(shape).IsValid()
    return {
        "file": path,
        "faces": faces,
        "solids": solids,
        "volume_mm3": props.Mass(),
        "valid": bool(valid),
    }


def main(argv):
    files = []
    expect_faces = None
    expect_volume = None
    as_json = False
    i = 0
    while i < len(argv):
        arg = argv[i]
        if arg == "--json":
            as_json = True
        elif arg == "--expect-faces":
            i += 1
            expect_faces = int(argv[i])
        elif arg == "--expect-volume":
            i += 1
            expect_volume = float(argv[i])
        elif arg.startswith("-"):
            sys.stderr.write(f"unknown option {arg}\n")
            return 2
        else:
            files.append(arg)
        i += 1
    if not files:
        sys.stderr.write("usage: check-step-occt.py FILE.stp [...]\n")
        return 2

    failed = False
    for path in files:
        try:
            result = measure(path)
        except Exception as error:  # noqa: BLE001 - report the reader's own message
            sys.stderr.write(f"{path}: {error}\n")
            failed = True
            continue
        if expect_faces is not None and result["faces"] != expect_faces:
            sys.stderr.write(
                f"{path}: expected {expect_faces} faces, OCCT found {result['faces']}\n"
            )
            failed = True
        if expect_volume is not None and abs(result["volume_mm3"] - expect_volume) > 1e-6 * max(1.0, abs(expect_volume)):
            sys.stderr.write(
                f"{path}: expected volume {expect_volume}, OCCT measured {result['volume_mm3']}\n"
            )
            failed = True
        if not result["valid"] or result["solids"] == 0:
            sys.stderr.write(f"{path}: OCCT did not find a valid closed solid\n")
            failed = True
        if as_json:
            print(json.dumps(result, sort_keys=True))
        else:
            print(
                f"{path}: {result['faces']} faces, {result['solids']} solid(s), "
                f"{result['volume_mm3']:.6f} mm^3, valid={result['valid']}"
            )
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
