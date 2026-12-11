#!/usr/bin/env python3
"""Recompute assembly-mate residuals from the solver's own output, independently.

The solver reports a pose per part and a residual per mate. This checker does not trust either: it
reads the *job* frames, applies the reported poses with its own quaternion arithmetic, and measures
every mate again. It also checks the reported residual against the recomputation, so a solver that
silently drops a mate or rounds a residual to zero fails.

Usage:
    python3 scripts/check-assembly-mates.py SOLUTION.json

`SOLUTION.json` is what `atlas assembly solve --job JOB.json --out SOLUTION.json` writes; its `job`
field names the input. Exit code 0 means every mate holds to 1e-6 mm / 1e-6 rad and the reported
numbers match. Anything else is a failure with the mate index printed.
"""

import json
import math
import sys

TOL_MM = 1e-6
TOL_RAD = 1e-6
TOL_REPORTED = 1e-9


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def cross(a, b):
    return [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]


def norm(a):
    return math.sqrt(dot(a, a))


def sub(a, b):
    return [x - y for x, y in zip(a, b)]


def add(a, b):
    return [x + y for x, y in zip(a, b)]


def scale(a, s):
    return [x * s for x in a]


def unit(a, what):
    length = norm(a)
    if length < 1e-12:
        raise SystemExit(f"fail: {what} has zero length")
    return scale(a, 1.0 / length)


def qrot(q, v):
    u = q[:3]
    w = q[3]
    t = scale(cross(u, v), 2.0)
    return add(add(v, scale(t, w)), cross(u, t))


def pose_point(pose, local):
    return add(qrot(pose["rotation"], local), pose["translation"])


def pose_vector(pose, local):
    return qrot(pose["rotation"], local)


def angle_between(a, b):
    return math.acos(max(-1.0, min(1.0, dot(a, b))))


def residual(mate, a_origin, a_axis, b_origin, b_axis):
    d = sub(b_origin, a_origin)
    kind = mate["kind"]
    if kind == "concentric":
        along = dot(d, a_axis)
        perp = sub(d, scale(a_axis, along))
        return norm(perp), angle_between(a_axis, b_axis)
    if kind == "coincident":
        off = dot(d, a_axis) - mate.get("offset_mm", 0.0)
        return abs(off), angle_between(scale(a_axis, -1.0), b_axis)
    if kind == "distance":
        off = dot(d, a_axis) - mate["distance_mm"]
        return abs(off), 0.0
    raise SystemExit(f"fail: unknown mate kind in job: {kind}")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    with open(sys.argv[1], encoding="utf-8") as handle:
        solution = json.load(handle)
    with open(solution["job"], encoding="utf-8") as handle:
        job = json.load(handle)

    poses = solution["poses"]
    reported = {entry["mate"]: entry for entry in solution["residuals"]}
    parts = {part["id"]: part for part in job["parts"]}

    worst_mm = 0.0
    worst_rad = 0.0
    for index, mate in enumerate(job["mates"]):
        for side in ("a", "b"):
            name = mate[side]["part"]
            if name not in poses:
                raise SystemExit(f"fail: mate {index} names part {name!r} with no solved pose")
            frame = mate[side]["frame"]
            if norm(unit(frame["axis"], f"mate {index} axis")) == 0.0:
                raise SystemExit(f"fail: mate {index} has a zero axis")
        a, b = mate["a"], mate["b"]
        a_pose = poses[a["part"]]
        b_pose = poses[b["part"]]
        a_origin = pose_point(a_pose, a["frame"]["origin"])
        a_axis = unit(pose_vector(a_pose, a["frame"]["axis"]), f"mate {index} a axis")
        b_origin = pose_point(b_pose, b["frame"]["origin"])
        b_axis = unit(pose_vector(b_pose, b["frame"]["axis"]), f"mate {index} b axis")
        mm, rad = residual(mate, a_origin, a_axis, b_origin, b_axis)
        if mm > TOL_MM or rad > TOL_RAD:
            raise SystemExit(
                f"fail: mate {index} ({mate['kind']}) is off by {mm:.6e} mm, {rad:.6e} rad"
            )
        entry = reported.get(index)
        if entry is None:
            raise SystemExit(f"fail: mate {index} has no reported residual")
        if abs(entry["residual_mm"] - mm) > TOL_REPORTED:
            raise SystemExit(
                f"fail: mate {index} reported {entry['residual_mm']:.6e} mm, recomputed {mm:.6e} mm"
            )
        worst_mm = max(worst_mm, mm)
        worst_rad = max(worst_rad, rad)

    # Independent pose check for the two-part pin-in-hole fixture: the block's hole (+x local)
    # becomes the pin (+z), its face normal (-x local) becomes -z, and its origin sits at z = 10.
    block = poses.get("block")
    if block is not None and len(parts) == 2 and job["mates"]:
        axis = pose_vector(block, [1.0, 0.0, 0.0])
        normal = pose_vector(block, [-1.0, 0.0, 0.0])
        origin = pose_point(block, [0.0, 0.0, 0.0])
        if max(abs(x - y) for x, y in zip(axis, [0.0, 0.0, 1.0])) > TOL_MM:
            raise SystemExit(f"fail: block +x maps to {axis}, expected [0, 0, 1]")
        if max(abs(x - y) for x, y in zip(normal, [0.0, 0.0, -1.0])) > TOL_MM:
            raise SystemExit(f"fail: block -x maps to {normal}, expected [0, 0, -1]")
        if abs(origin[2] - 10.0) > TOL_MM:
            raise SystemExit(f"fail: block origin is {origin}, expected z = 10")

    print(
        f"ok: {len(job['mates'])} mate(s) recomputed from the solved poses; "
        f"worst {worst_mm:.3e} mm, {worst_rad:.3e} rad; reported residuals match"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
