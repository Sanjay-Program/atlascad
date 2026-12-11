#!/usr/bin/env python3
"""Read an AtlasCAD DXF with ezdxf and check the semantic tolerance callout independently.

This is deliberately **not** AtlasCAD's reader. ezdxf parses the file, and this script re-derives
the frame's meaning from the DXF `TOLERANCE` content with its own tokeniser, then compares that to
the values the caller expects. A writer that dropped the entity, wrote it as loose lines, changed
the insertion point or scrambled the datum order fails here.

Usage:
    python3 scripts/check-dxf-gdt.py FILE.dxf --expect-content "FLATNESS 0.05 A B" \\
        --expect-insert 20,40 [--expect-layer 0]

Exit status is 2 when ezdxf cannot read or audit the file, and 1 when an expectation does not hold.
"""

import sys

try:
    import ezdxf
except ImportError:  # pragma: no cover - the dependency is the point of the script
    sys.stderr.write(
        "ezdxf is not installed. Install the independent reader with:\n"
        "  python3 -m pip install --user ezdxf\n"
    )
    raise SystemExit(2)

TOL_MM = 1e-6


def parse_content(content):
    """Tokenise `CHARACTERISTIC tolerance datum...` with this script's own parser."""
    parts = content.split()
    if len(parts) < 2:
        raise ValueError(f"content {content!r} is not a frame")
    characteristic = parts[0]
    tolerance = float(parts[1])
    return characteristic, tolerance, parts[2:]


def option(argv, name, default=None):
    if name in argv:
        index = argv.index(name)
        if index + 1 >= len(argv):
            raise SystemExit(f"{name} needs a value")
        return argv[index + 1]
    return default


def main(argv):
    positional = []
    skip = 0
    for index, arg in enumerate(argv):
        if skip:
            skip -= 1
            continue
        if arg in ("--expect-content", "--expect-insert", "--expect-layer"):
            skip = 1
            continue
        if arg.startswith("-"):
            raise SystemExit(f"unknown option {arg}")
        positional.append(arg)
    files = positional
    if len(files) != 1:
        raise SystemExit(__doc__)

    expected_content = option(argv, "--expect-content")
    expected_insert = option(argv, "--expect-insert")
    expected_layer = option(argv, "--expect-layer", "0")
    if expected_content is None or expected_insert is None:
        raise SystemExit("--expect-content and --expect-insert are required")

    try:
        document = ezdxf.readfile(files[0])
    except Exception as error:  # noqa: BLE001 - ezdxf's own message is the useful one
        sys.stderr.write(f"fail: ezdxf cannot read {files[0]}: {error}\n")
        return 2

    auditor = document.audit()
    if auditor.has_errors:
        sys.stderr.write(f"fail: ezdxf audit reported errors: {list(auditor.errors)}\n")
        return 2

    tolerances = list(document.modelspace().query("TOLERANCE"))
    if len(tolerances) != 1:
        sys.stderr.write(f"fail: expected exactly 1 TOLERANCE entity, ezdxf found {len(tolerances)}\n")
        return 1
    entity = tolerances[0]

    content = entity.dxf.content
    if content != expected_content:
        sys.stderr.write(f"fail: content is {content!r}, expected {expected_content!r}\n")
        return 1

    characteristic, tolerance, datums = parse_content(content)
    expected_characteristic, expected_tolerance, expected_datums = parse_content(expected_content)
    if characteristic != expected_characteristic:
        sys.stderr.write(f"fail: characteristic is {characteristic}, expected {expected_characteristic}\n")
        return 1
    if abs(tolerance - expected_tolerance) > TOL_MM:
        sys.stderr.write(f"fail: tolerance is {tolerance}, expected {expected_tolerance}\n")
        return 1
    if datums != expected_datums:
        sys.stderr.write(f"fail: datums are {datums}, expected {expected_datums}\n")
        return 1

    ex, ey = (float(value) for value in expected_insert.split(","))
    insert = entity.dxf.insert
    if abs(insert.x - ex) > TOL_MM or abs(insert.y - ey) > TOL_MM:
        sys.stderr.write(f"fail: insert is ({insert.x}, {insert.y}), expected ({ex}, {ey})\n")
        return 1
    if entity.dxf.layer != expected_layer:
        sys.stderr.write(f"fail: layer is {entity.dxf.layer!r}, expected {expected_layer!r}\n")
        return 1

    print(
        f"ok: ezdxf read one TOLERANCE entity on layer {entity.dxf.layer}: "
        f"{characteristic} {tolerance} datums={datums} at ({insert.x}, {insert.y})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
