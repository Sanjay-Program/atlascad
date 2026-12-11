//! Assembly mates: rigid poses, feature frames and a solver that lands a part on the pose its mates
//! imply — or refuses and says how far off it still is.
//!
//! # What a mate is here
//!
//! A mate constrains two [`Frame`]s: a point and a unit axis on each part. The frames live in each
//! part's own coordinates, so the solver's job is the pose of the moving part that makes the
//! constraint exact.
//!
//! * [`Mate::Concentric`] — the axes are collinear and point the same way; the origins may slide
//!   along the axis (a shaft in a hole).
//! * [`Mate::Coincident`] — the mating planes face each other (their normals are opposite) and the
//!   moving plane sits `offset_mm` from the fixed plane along the fixed axis; the parts may slide in
//!   the plane.
//! * [`Mate::Distance`] — the moving frame origin is `distance_mm` from the fixed origin along the
//!   fixed axis; orientation is untouched.
//!
//! # What the solver guarantees
//!
//! A part with at least one mate is solved against its parent by fixed-point iteration until every
//! mate's residual is below `1e-9` mm and `1e-9` rad. If the mates cannot all hold at once — two
//! coincident mates demanding different offsets, a perpendicular pair that cannot align — the
//! iteration does not converge and [`AssemblyError::NotConverged`] names the worst mate and its
//! residual. There is no "best effort" pose returned as success.
//!
//! # What it deliberately does not do
//!
//! * Mates are supported between a part and its **parent**, one level. A mate to a grandparent or
//!   between two siblings is refused by name; solving that needs a global nonlinear system, which
//!   this module does not pretend to have.
//! * Only the three mate types above exist. Angle, tangent, gear and rack mates are absent.
//! * Degrees of freedom are not counted or reported, so a pose that is only partly constrained is
//!   returned as *the* pose, not as one of many. Callers that need to know what is free must check
//!   the residuals themselves.
//! * This crate knows nothing about meshes, bodies or files: it maps frames to poses. Applying the
//!   pose to geometry is the caller's job.

#![deny(missing_docs)]

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// A point or direction in millimetres.
pub type Vec3 = [f64; 3];

/// Why a mate set could not be turned into poses.
#[derive(Debug, Clone, Error, PartialEq)]
pub enum AssemblyError {
    /// The input is malformed, such as a zero-length axis or an unknown part reference.
    #[error("{0}")]
    Invalid(String),
    /// The mates cannot all hold at once, or the iteration did not settle.
    #[error(
        "mate {mate} is still off by {residual_mm:.6} mm and {residual_rad:.6} rad after \
         {iterations} iterations; the mates are inconsistent or the part is over-constrained"
    )]
    NotConverged {
        /// Index of the worst mate in [`Assembly::mates`].
        mate: usize,
        /// Worst translational residual, millimetres.
        residual_mm: f64,
        /// Worst rotational residual, radians.
        residual_rad: f64,
        /// Iterations performed before giving up.
        iterations: usize,
    },
}

/// The largest translational residual a solved mate may have, in millimetres.
pub const POSITION_TOLERANCE_MM: f64 = 1e-9;
/// The largest rotational residual a solved mate may have, in radians.
pub const ANGLE_TOLERANCE_RAD: f64 = 1e-9;
/// Iterations allowed per moving part before the solve is declared non-convergent.
pub const MAX_ITERATIONS: usize = 200;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn finite3(a: Vec3) -> bool {
    a.iter().all(|value| value.is_finite())
}

/// A unit direction, or an error naming the vector that was not one.
fn unit(a: Vec3, what: &str) -> Result<Vec3, AssemblyError> {
    if !finite3(a) {
        return Err(AssemblyError::Invalid(format!(
            "{what} has a non-finite component"
        )));
    }
    let length = norm(a);
    if length < 1e-12 {
        return Err(AssemblyError::Invalid(format!("{what} has zero length")));
    }
    Ok(scale(a, 1.0 / length))
}

/// A rotation as a unit quaternion `[x, y, z, w]`.
pub type Quat = [f64; 4];

fn qmul(a: Quat, b: Quat) -> Quat {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn qrot(q: Quat, v: Vec3) -> Vec3 {
    let u = [q[0], q[1], q[2]];
    let t = cross(u, v);
    let t = scale(t, 2.0);
    add(add(v, scale(t, q[3])), cross(u, t))
}

/// The shortest rotation taking `from` to `to`, both unit vectors.
fn qfrom_two_vectors(from: Vec3, to: Vec3) -> Quat {
    let d = dot(from, to);
    let c = cross(from, to);
    if norm(c) < 1e-15 {
        if d > 0.0 {
            return [0.0, 0.0, 0.0, 1.0];
        }
        // Opposite vectors: rotate 180° about any perpendicular.
        let seed = if from[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let axis = unit(cross(from, seed), "axis").unwrap_or([0.0, 1.0, 0.0]);
        return [axis[0], axis[1], axis[2], 0.0];
    }
    let q = [c[0], c[1], c[2], 1.0 + d];
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
}

/// The angle in radians between two unit vectors.
fn angle_between(a: Vec3, b: Vec3) -> f64 {
    dot(a, b).clamp(-1.0, 1.0).acos()
}

/// The rigid placement of a part: rotate, then translate.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    /// Translation in millimetres.
    pub translation: Vec3,
    /// Rotation as `[x, y, z, w]`.
    pub rotation: Quat,
}

impl Default for Pose {
    fn default() -> Self {
        Self::identity()
    }
}

impl Pose {
    /// The identity pose.
    pub fn identity() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
    }

    /// A pose from a translation and a raw quaternion, which is normalised.
    pub fn new(translation: Vec3, rotation: Quat) -> Result<Self, AssemblyError> {
        if !finite3(translation) {
            return Err(AssemblyError::Invalid(
                "a pose translation has a non-finite component".into(),
            ));
        }
        if rotation.iter().any(|value| !value.is_finite()) {
            return Err(AssemblyError::Invalid(
                "a pose rotation has a non-finite component".into(),
            ));
        }
        let n = (rotation[0] * rotation[0]
            + rotation[1] * rotation[1]
            + rotation[2] * rotation[2]
            + rotation[3] * rotation[3])
            .sqrt();
        if n < 1e-12 {
            return Err(AssemblyError::Invalid(
                "a pose rotation quaternion has zero length".into(),
            ));
        }
        Ok(Self {
            translation,
            rotation: [
                rotation[0] / n,
                rotation[1] / n,
                rotation[2] / n,
                rotation[3] / n,
            ],
        })
    }

    /// A pure translation.
    pub fn from_translation(translation: Vec3) -> Result<Self, AssemblyError> {
        Self::new(translation, [0.0, 0.0, 0.0, 1.0])
    }

    /// A rotation of `angle_rad` about `axis`, with the given translation.
    pub fn from_axis_angle(
        translation: Vec3,
        axis: Vec3,
        angle_rad: f64,
    ) -> Result<Self, AssemblyError> {
        if !angle_rad.is_finite() {
            return Err(AssemblyError::Invalid("a pose angle is not finite".into()));
        }
        let axis = unit(axis, "a pose axis")?;
        let half = angle_rad / 2.0;
        let s = half.sin();
        Self::new(
            translation,
            [axis[0] * s, axis[1] * s, axis[2] * s, half.cos()],
        )
    }

    /// A local point in world coordinates.
    pub fn point(&self, local: Vec3) -> Vec3 {
        add(qrot(self.rotation, local), self.translation)
    }

    /// A local direction in world coordinates, without translation.
    pub fn vector(&self, local: Vec3) -> Vec3 {
        qrot(self.rotation, local)
    }

    /// `self` followed by `child`'s placement: the pose of a child of this part.
    pub fn compose(&self, child: &Pose) -> Pose {
        Pose {
            translation: self.point(child.translation),
            rotation: qmul(self.rotation, child.rotation),
        }
    }

    /// The inverse placement.
    pub fn inverse(&self) -> Pose {
        // Conjugate is the inverse for a unit quaternion.
        let q = [
            -self.rotation[0],
            -self.rotation[1],
            -self.rotation[2],
            self.rotation[3],
        ];
        Pose {
            translation: scale(qrot(q, self.translation), -1.0),
            rotation: q,
        }
    }
}

/// A point and a unit axis in a part's own coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// The point, in millimetres.
    pub origin: Vec3,
    /// The axis, normalised by [`Frame::new`]. A serialised frame is validated when solved.
    pub axis: Vec3,
}

impl Frame {
    /// A frame with a normalised axis.
    pub fn new(origin: Vec3, axis: Vec3) -> Result<Self, AssemblyError> {
        if !finite3(origin) {
            return Err(AssemblyError::Invalid(
                "a frame origin has a non-finite component".into(),
            ));
        }
        Ok(Self {
            origin,
            axis: unit(axis, "a frame axis")?,
        })
    }
}

/// A frame together with the part it belongs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameRef {
    /// The part id, as named in [`Assembly::parts`].
    pub part: String,
    /// The frame, in that part's coordinates.
    pub frame: Frame,
}

impl FrameRef {
    /// A frame reference on `part`.
    pub fn new(part: impl Into<String>, frame: Frame) -> Self {
        Self {
            part: part.into(),
            frame,
        }
    }
}

/// One constraint between a moving part's frame and its parent's frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mate {
    /// Collinear axes pointing the same way; the origins may slide along the axis.
    Concentric {
        /// The fixed (parent) frame.
        a: FrameRef,
        /// The moving frame.
        b: FrameRef,
    },
    /// Opposed plane normals `offset_mm` apart along the fixed axis; in-plane sliding is free.
    Coincident {
        /// The fixed (parent) frame.
        a: FrameRef,
        /// The moving frame.
        b: FrameRef,
        /// Signed distance from the fixed plane to the moving plane along `a.axis`, millimetres.
        #[serde(default)]
        offset_mm: f64,
    },
    /// The moving origin `distance_mm` from the fixed origin along the fixed axis; orientation free.
    Distance {
        /// The fixed (parent) frame.
        a: FrameRef,
        /// The moving frame.
        b: FrameRef,
        /// Signed distance along `a.axis`, millimetres.
        distance_mm: f64,
    },
}

impl Mate {
    /// The moving frame of this mate.
    fn moving(&self) -> (&FrameRef, &FrameRef) {
        match self {
            Mate::Concentric { a, b }
            | Mate::Coincident { a, b, .. }
            | Mate::Distance { a, b, .. } => (a, b),
        }
    }

    /// The residual of this mate for the given world frames: `(millimetres, radians)`.
    fn residual(&self, a_origin: Vec3, a_axis: Vec3, b_origin: Vec3, b_axis: Vec3) -> (f64, f64) {
        let d = sub(b_origin, a_origin);
        match self {
            Mate::Concentric { .. } => {
                let along = dot(d, a_axis);
                let perp = sub(d, scale(a_axis, along));
                (norm(perp), angle_between(a_axis, b_axis))
            }
            Mate::Coincident { offset_mm, .. } => {
                let off = dot(d, a_axis) - offset_mm;
                (off.abs(), angle_between(scale(a_axis, -1.0), b_axis))
            }
            Mate::Distance { distance_mm, .. } => {
                let off = dot(d, a_axis) - distance_mm;
                (off.abs(), 0.0)
            }
        }
    }
}

/// A component of the assembly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// Unique id referenced by mates.
    pub id: String,
    /// The parent this part is mated to; `None` means the part is fixed in world coordinates.
    #[serde(default)]
    pub parent: Option<String>,
    /// The starting pose. A root part is fixed at this world pose; a moving part starts here in its
    /// parent's coordinates, and the mates move it from there.
    #[serde(default)]
    pub pose: Pose,
}

/// A set of parts and the mates between each moving part and its parent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Assembly {
    /// Every part, at most one parent of another.
    pub parts: Vec<Part>,
    /// The mates.
    #[serde(default)]
    pub mates: Vec<Mate>,
}

/// One mate's residual in a solved assembly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MateResidual {
    /// Index into [`Assembly::mates`].
    pub mate: usize,
    /// The mate's JSON kind, such as `concentric`.
    pub kind: String,
    /// Worst translational residual, millimetres.
    pub residual_mm: f64,
    /// Worst rotational residual, radians.
    pub residual_rad: f64,
}

/// The result of a solve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Solution {
    /// The solved pose of every part, by id.
    pub poses: BTreeMap<String, Pose>,
    /// The residual of every mate, in input order.
    pub residuals: Vec<MateResidual>,
    /// Total iterations over all moving parts.
    pub iterations: usize,
}

impl Assembly {
    /// Solve the mates and return every part's world pose.
    pub fn solve(&self) -> Result<Solution, AssemblyError> {
        self.validate()?;
        let order = self.order()?;
        let mut poses: BTreeMap<String, Pose> = BTreeMap::new();
        let mut residuals: Vec<MateResidual> = Vec::new();
        let mut iterations = 0;

        for index in order {
            let part = &self.parts[index];
            let parent = match &part.parent {
                None => {
                    poses.insert(part.id.clone(), part.pose);
                    continue;
                }
                Some(parent) => parent,
            };
            let parent_pose = *poses.get(parent).ok_or_else(|| {
                AssemblyError::Invalid(format!(
                    "part `{}` is solved before its parent `{parent}`",
                    part.id
                ))
            })?;
            let mine: Vec<usize> = self
                .mates
                .iter()
                .enumerate()
                .filter(|(_, mate)| mate.moving().1.part == part.id)
                .map(|(index, _)| index)
                .collect();
            if mine.is_empty() {
                poses.insert(part.id.clone(), parent_pose.compose(&part.pose));
                continue;
            }
            let (pose, solved_iterations) = solve_part(&parent_pose, part, &self.mates, &mine)?;
            iterations += solved_iterations;
            for &mate in &mine {
                let frames = self.mate_frames(mate, &parent_pose, &pose)?;
                let (mm, rad) = self.mates[mate].residual(
                    frames.a_origin,
                    frames.a_axis,
                    frames.b_origin,
                    frames.b_axis,
                );
                residuals.push(MateResidual {
                    mate,
                    kind: mate_kind(&self.mates[mate]).to_string(),
                    residual_mm: mm,
                    residual_rad: rad,
                });
            }
            poses.insert(part.id.clone(), pose);
        }
        // Residuals for mates that belong to a moving part are already recorded; put them in mate
        // order so a caller can zip with the input.
        residuals.sort_by_key(|residual| residual.mate);
        Ok(Solution {
            poses,
            residuals,
            iterations,
        })
    }

    /// Validate ids, parents, frames and values before solving.
    fn validate(&self) -> Result<(), AssemblyError> {
        if self.parts.is_empty() {
            return Err(AssemblyError::Invalid("the assembly has no parts".into()));
        }
        let mut ids = BTreeSet::new();
        for part in &self.parts {
            if part.id.trim().is_empty() {
                return Err(AssemblyError::Invalid("a part has an empty id".into()));
            }
            if !ids.insert(part.id.as_str()) {
                return Err(AssemblyError::Invalid(format!(
                    "part id `{}` appears more than once",
                    part.id
                )));
            }
            if !finite3(part.pose.translation) {
                return Err(AssemblyError::Invalid(format!(
                    "part `{}` has a non-finite pose translation",
                    part.id
                )));
            }
            if part.pose.rotation.iter().any(|value| !value.is_finite()) {
                return Err(AssemblyError::Invalid(format!(
                    "part `{}` has a non-finite pose rotation",
                    part.id
                )));
            }
        }
        for (index, mate) in self.mates.iter().enumerate() {
            let (a, b) = mate.moving();
            for frame in [a, b] {
                if !ids.contains(frame.part.as_str()) {
                    return Err(AssemblyError::Invalid(format!(
                        "mate {index} references unknown part `{}`",
                        frame.part
                    )));
                }
                if !finite3(frame.frame.origin) {
                    return Err(AssemblyError::Invalid(format!(
                        "mate {index} has a non-finite frame origin"
                    )));
                }
                unit(frame.frame.axis, "a mate axis").map_err(|error| match error {
                    AssemblyError::Invalid(reason) => {
                        AssemblyError::Invalid(format!("mate {index}: {reason}"))
                    }
                    other => other,
                })?;
            }
            if a.part == b.part {
                return Err(AssemblyError::Invalid(format!(
                    "mate {index} constrains part `{}` to itself",
                    a.part
                )));
            }
            if let Some(moving) = self.parts.iter().find(|part| part.id == b.part)
                && moving.parent.is_none()
            {
                return Err(AssemblyError::Invalid(format!(
                    "mate {index} moves part `{}`, which has no parent and is fixed",
                    b.part
                )));
            }
            match mate {
                Mate::Coincident { offset_mm, .. } if !offset_mm.is_finite() => {
                    return Err(AssemblyError::Invalid(format!(
                        "mate {index} has a non-finite offset"
                    )));
                }
                Mate::Distance { distance_mm, .. }
                    if !distance_mm.is_finite() || *distance_mm < 0.0 =>
                {
                    return Err(AssemblyError::Invalid(format!(
                        "mate {index} has a distance that is not a non-negative finite value"
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Indices of the parts, parents before children.
    fn order(&self) -> Result<Vec<usize>, AssemblyError> {
        let index_of = |id: &str| self.parts.iter().position(|part| part.id == id);
        let mut order = Vec::with_capacity(self.parts.len());
        let mut done = BTreeSet::new();
        // Depth is found by walking parents; a cycle or a missing parent is refused.
        let mut depths = Vec::with_capacity(self.parts.len());
        for part in &self.parts {
            let mut depth = 0;
            let mut cursor = part.parent.as_deref();
            let mut chain = BTreeSet::new();
            while let Some(parent) = cursor {
                if !chain.insert(parent) {
                    return Err(AssemblyError::Invalid(format!(
                        "part `{}` has a parent cycle through `{parent}`",
                        part.id
                    )));
                }
                depth += 1;
                if depth > self.parts.len() {
                    return Err(AssemblyError::Invalid(
                        "the parent chain is longer than the part list".into(),
                    ));
                }
                let parent_part = index_of(parent).and_then(|index| self.parts.get(index));
                let parent_part = parent_part.ok_or_else(|| {
                    AssemblyError::Invalid(format!(
                        "part `{}` names unknown parent `{parent}`",
                        part.id
                    ))
                })?;
                cursor = parent_part.parent.as_deref();
            }
            depths.push(depth);
        }
        let max_depth = depths.iter().copied().max().unwrap_or(0);
        for depth in 0..=max_depth {
            for (index, part) in self.parts.iter().enumerate() {
                if depths[index] == depth {
                    order.push(index);
                    done.insert(part.id.clone());
                }
            }
        }
        Ok(order)
    }

    fn mate_frames(
        &self,
        mate: usize,
        parent_pose: &Pose,
        moving_pose: &Pose,
    ) -> Result<WorldFrames, AssemblyError> {
        let (a, b) = self.mates[mate].moving();
        Ok(WorldFrames {
            a_origin: parent_pose.point(a.frame.origin),
            a_axis: unit(parent_pose.vector(a.frame.axis), "a mate axis")?,
            b_origin: moving_pose.point(b.frame.origin),
            b_axis: unit(moving_pose.vector(b.frame.axis), "a mate axis")?,
        })
    }
}

/// Both sides of one mate, in world coordinates.
struct WorldFrames {
    a_origin: Vec3,
    a_axis: Vec3,
    b_origin: Vec3,
    b_axis: Vec3,
}

fn mate_kind(mate: &Mate) -> &'static str {
    match mate {
        Mate::Concentric { .. } => "concentric",
        Mate::Coincident { .. } => "coincident",
        Mate::Distance { .. } => "distance",
    }
}

/// Solve one moving part against its already-solved parent.
fn solve_part(
    parent_pose: &Pose,
    part: &Part,
    mates: &[Mate],
    mine: &[usize],
) -> Result<(Pose, usize), AssemblyError> {
    // Every mate on this part must name the part's parent on its fixed side.
    let parent_id = part
        .parent
        .as_deref()
        .ok_or_else(|| AssemblyError::Invalid("a moving part has no parent".into()))?;
    for &index in mine {
        let (a, _) = mates[index].moving();
        if a.part != parent_id {
            return Err(AssemblyError::Invalid(format!(
                "mate {index} on part `{}` is anchored to `{}`, but a part may only be mated to its \
                 parent `{parent_id}`",
                part.id, a.part
            )));
        }
    }

    let mut pose = parent_pose.compose(&part.pose);
    let mut worst = (0.0_f64, 0.0_f64);
    let mut worst_index = mine.first().copied().unwrap_or(0);
    for iteration in 1..=MAX_ITERATIONS {
        for &index in mine {
            let (a, b) = mates[index].moving();
            let a_origin = parent_pose.point(a.frame.origin);
            let a_axis = unit(parent_pose.vector(a.frame.axis), "a mate axis")?;
            let b_origin = pose.point(b.frame.origin);
            let b_axis = unit(pose.vector(b.frame.axis), "a mate axis")?;

            // Rotation correction and the world point it turns about.
            let (target_axis, translation_error) = match &mates[index] {
                Mate::Concentric { .. } => (a_axis, {
                    let d = sub(b_origin, a_origin);
                    scale(sub(d, scale(a_axis, dot(d, a_axis))), -1.0)
                }),
                Mate::Coincident { offset_mm, .. } => {
                    let off = dot(sub(b_origin, a_origin), a_axis) - offset_mm;
                    (scale(a_axis, -1.0), scale(a_axis, -off))
                }
                Mate::Distance { distance_mm, .. } => {
                    let off = dot(sub(b_origin, a_origin), a_axis) - distance_mm;
                    (b_axis, scale(a_axis, -off))
                }
            };

            let q = qfrom_two_vectors(b_axis, target_axis);
            // Rotate about the moving frame origin so the correction does not drift the point it
            // was computed at, then apply the translation.
            pose.translation = add(b_origin, qrot(q, sub(pose.translation, b_origin)));
            pose.rotation = qmul(q, pose.rotation);
            pose.translation = add(pose.translation, translation_error);
        }
        // Convergence is judged on every mate measured at the *final* pose of this sweep. An
        // earlier per-mate measurement would let the last correction hide the first mate's error.
        worst = (0.0, 0.0);
        worst_index = mine.first().copied().unwrap_or(0);
        for &index in mine {
            let (a, b) = mates[index].moving();
            let a_origin = parent_pose.point(a.frame.origin);
            let a_axis = unit(parent_pose.vector(a.frame.axis), "a mate axis")?;
            let b_origin = pose.point(b.frame.origin);
            let b_axis = unit(pose.vector(b.frame.axis), "a mate axis")?;
            let (mm, rad) = mates[index].residual(a_origin, a_axis, b_origin, b_axis);
            if mm > worst.0 || rad > worst.1 {
                worst = (mm.max(worst.0), rad.max(worst.1));
                worst_index = index;
            }
        }
        if worst.0 <= POSITION_TOLERANCE_MM && worst.1 <= ANGLE_TOLERANCE_RAD {
            return Ok((pose, iteration));
        }
        if iteration == MAX_ITERATIONS {
            return Err(AssemblyError::NotConverged {
                mate: worst_index,
                residual_mm: worst.0,
                residual_rad: worst.1,
                iterations: iteration,
            });
        }
    }
    Err(AssemblyError::NotConverged {
        mate: worst_index,
        residual_mm: worst.0,
        residual_rad: worst.1,
        iterations: MAX_ITERATIONS,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    fn frame(origin: Vec3, axis: Vec3) -> Frame {
        Frame::new(origin, axis).unwrap()
    }

    fn mate(a: Frame, b: Frame, kind: &str) -> Mate {
        let a = FrameRef::new("base", a);
        let b = FrameRef::new("part", b);
        match kind {
            "concentric" => Mate::Concentric { a, b },
            "coincident" => Mate::Coincident {
                a,
                b,
                offset_mm: 0.0,
            },
            "distance" => Mate::Distance {
                a,
                b,
                distance_mm: 0.0,
            },
            other => panic!("unknown kind {other}"),
        }
    }

    fn two_parts(mate: Mate, pose: Pose) -> Assembly {
        Assembly {
            parts: vec![
                Part {
                    id: "base".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
                Part {
                    id: "part".into(),
                    parent: Some("base".into()),
                    pose,
                },
            ],
            mates: vec![mate],
        }
    }

    fn close(a: Vec3, b: Vec3, tol: f64) -> bool {
        sub(a, b).iter().all(|value| value.abs() <= tol)
    }

    #[test]
    fn concentric_slides_along_the_axis_and_centres_the_rest() {
        let assembly = two_parts(
            mate(
                frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
                frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
                "concentric",
            ),
            Pose::from_translation([5.0, 3.0, 2.0]).unwrap(),
        );
        let solved = assembly.solve().unwrap();
        let pose = solved.poses["part"];
        // x and y are centred on the axis; z is free and stays where it started.
        assert!(close(pose.translation, [0.0, 0.0, 2.0], 1e-9), "{pose:?}");
        assert!(solved.residuals[0].residual_mm <= POSITION_TOLERANCE_MM);
    }

    #[test]
    fn concentric_turns_a_local_axis_onto_the_fixed_axis() {
        let assembly = two_parts(
            mate(
                frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
                frame([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                "concentric",
            ),
            Pose::identity(),
        );
        let pose = assembly.solve().unwrap().poses["part"];
        assert!(close(pose.vector([1.0, 0.0, 0.0]), [0.0, 0.0, 1.0], 1e-9));
        assert!(close(pose.translation, [0.0, 0.0, 0.0], 1e-9));
    }

    #[test]
    fn coincident_puts_the_plane_at_the_offset() {
        let a = frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let b = frame([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
        let assembly = two_parts(
            Mate::Coincident {
                a: FrameRef::new("base", a),
                b: FrameRef::new("part", b),
                offset_mm: 10.0,
            },
            Pose::from_translation([5.0, 3.0, 0.0]).unwrap(),
        );
        let pose = assembly.solve().unwrap().poses["part"];
        // In-plane sliding is free: x and y stay, the plane lands 10 mm along the fixed axis.
        assert!(close(pose.translation, [5.0, 3.0, 10.0], 1e-9), "{pose:?}");
        assert!(close(pose.vector([0.0, 0.0, -1.0]), [0.0, 0.0, -1.0], 1e-9));
    }

    #[test]
    fn a_pin_in_a_hole_lands_on_the_analytically_predicted_pose() {
        // A hole along the block's local +x and a mounting face whose normal is local -x. The fixed
        // pin is +z at the origin and the fixed plate's normal is +z, 10 mm above the pin's origin.
        let assembly = Assembly {
            parts: vec![
                Part {
                    id: "base".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
                Part {
                    id: "block".into(),
                    parent: Some("base".into()),
                    pose: Pose::from_translation([7.0, -2.0, 3.0]).unwrap(),
                },
            ],
            mates: vec![
                Mate::Concentric {
                    a: FrameRef::new("base", frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0])),
                    b: FrameRef::new("block", frame([0.0, 0.0, 0.0], [1.0, 0.0, 0.0])),
                },
                Mate::Coincident {
                    a: FrameRef::new("base", frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0])),
                    b: FrameRef::new("block", frame([0.0, 0.0, 0.0], [-1.0, 0.0, 0.0])),
                    offset_mm: 10.0,
                },
            ],
        };
        let solved = assembly.solve().unwrap();
        let pose = solved.poses["block"];
        // The hole axis +x has to become the pin axis +z, and the face normal -x has to become
        // the plate normal -z.
        assert!(close(pose.vector([1.0, 0.0, 0.0]), [0.0, 0.0, 1.0], 1e-9));
        assert!(close(pose.vector([-1.0, 0.0, 0.0]), [0.0, 0.0, -1.0], 1e-9));
        assert!(close(pose.point([0.0, 0.0, 0.0]), [0.0, 0.0, 10.0], 1e-9));
        for residual in &solved.residuals {
            assert!(
                residual.residual_mm <= POSITION_TOLERANCE_MM,
                "{residual:?}"
            );
            assert!(residual.residual_rad <= ANGLE_TOLERANCE_RAD, "{residual:?}");
        }
    }

    #[test]
    fn distance_measures_along_the_fixed_axis() {
        let assembly = two_parts(
            Mate::Distance {
                a: FrameRef::new("base", frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0])),
                b: FrameRef::new("part", frame([0.0, 0.0, -5.0], [0.0, 0.0, 1.0])),
                distance_mm: 10.0,
            },
            Pose::identity(),
        );
        let pose = assembly.solve().unwrap().poses["part"];
        // The frame sits at local z = -5, so the part origin must move to z = 15 for the frame to
        // be 10 mm from the fixed origin.
        assert!(close(pose.translation, [0.0, 0.0, 15.0], 1e-9), "{pose:?}");
    }

    #[test]
    fn inconsistent_mates_are_refused_with_the_residual() {
        let a = frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let b = frame([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
        let assembly = Assembly {
            parts: vec![
                Part {
                    id: "base".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
                Part {
                    id: "part".into(),
                    parent: Some("base".into()),
                    pose: Pose::identity(),
                },
            ],
            mates: vec![
                Mate::Coincident {
                    a: FrameRef::new("base", a),
                    b: FrameRef::new("part", b),
                    offset_mm: 10.0,
                },
                Mate::Coincident {
                    a: FrameRef::new("base", a),
                    b: FrameRef::new("part", b),
                    offset_mm: 12.0,
                },
            ],
        };
        match assembly.solve() {
            Err(AssemblyError::NotConverged { residual_mm, .. }) => {
                assert!(
                    residual_mm > 1.0,
                    "the refusal names a real residual: {residual_mm}"
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        // The user-facing reason is not a shrug.
        let message = assembly.solve().unwrap_err().to_string();
        assert!(message.contains("over-constrained"), "{message}");
    }

    #[test]
    fn a_mate_to_a_grandparent_is_refused_by_name() {
        let assembly = Assembly {
            parts: vec![
                Part {
                    id: "base".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
                Part {
                    id: "mid".into(),
                    parent: Some("base".into()),
                    pose: Pose::identity(),
                },
                Part {
                    id: "leaf".into(),
                    parent: Some("mid".into()),
                    pose: Pose::identity(),
                },
            ],
            mates: vec![Mate::Concentric {
                a: FrameRef::new("base", frame([0.0; 3], [0.0, 0.0, 1.0])),
                b: FrameRef::new("leaf", frame([0.0; 3], [0.0, 0.0, 1.0])),
            }],
        };
        let error = assembly.solve().unwrap_err().to_string();
        assert!(error.contains("parent `mid`"), "{error}");
    }

    #[test]
    fn a_mate_moving_a_fixed_part_is_refused() {
        let assembly = Assembly {
            parts: vec![
                Part {
                    id: "base".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
                Part {
                    id: "other".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
            ],
            mates: vec![Mate::Concentric {
                a: FrameRef::new("base", frame([0.0; 3], [0.0, 0.0, 1.0])),
                b: FrameRef::new("other", frame([0.0; 3], [0.0, 0.0, 1.0])),
            }],
        };
        let error = assembly.solve().unwrap_err().to_string();
        assert!(error.contains("fixed"), "{error}");
    }

    #[test]
    fn zero_length_axes_and_non_finite_values_are_invalid() {
        assert!(Frame::new([0.0; 3], [0.0; 3]).is_err());
        assert!(Frame::new([f64::NAN, 0.0, 0.0], [0.0, 0.0, 1.0]).is_err());
        assert!(Pose::new([0.0; 3], [0.0; 4]).is_err());
        assert!(Pose::from_axis_angle([0.0; 3], [0.0, 0.0, 1.0], f64::INFINITY).is_err());
        let mut assembly = two_parts(
            mate(
                frame([0.0; 3], [0.0, 0.0, 1.0]),
                frame([0.0; 3], [0.0, 0.0, 1.0]),
                "concentric",
            ),
            Pose::identity(),
        );
        assembly.parts[1].pose.translation[0] = f64::NAN;
        assert!(assembly.solve().is_err());
    }

    #[test]
    fn duplicate_ids_and_parent_cycles_are_refused() {
        let duplicated = Assembly {
            parts: vec![
                Part {
                    id: "same".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
                Part {
                    id: "same".into(),
                    parent: None,
                    pose: Pose::identity(),
                },
            ],
            mates: Vec::new(),
        };
        assert!(
            duplicated
                .solve()
                .unwrap_err()
                .to_string()
                .contains("more than once")
        );

        let cycle = Assembly {
            parts: vec![
                Part {
                    id: "a".into(),
                    parent: Some("b".into()),
                    pose: Pose::identity(),
                },
                Part {
                    id: "b".into(),
                    parent: Some("a".into()),
                    pose: Pose::identity(),
                },
            ],
            mates: Vec::new(),
        };
        assert!(cycle.solve().unwrap_err().to_string().contains("cycle"));
    }

    #[test]
    fn a_job_json_round_trips_through_serde() {
        let json = r#"{
            "parts": [
                {"id": "base", "pose": {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1]}},
                {"id": "shaft", "parent": "base",
                 "pose": {"translation": [4, 9, 0], "rotation": [0, 0, 0, 1]}}
            ],
            "mates": [{
                "kind": "concentric",
                "a": {"part": "base", "frame": {"origin": [0, 0, 0], "axis": [0, 0, 1]}},
                "b": {"part": "shaft", "frame": {"origin": [0, 0, 0], "axis": [0, 0, 1]}}
            }]
        }"#;
        let assembly: Assembly = serde_json::from_str(json).unwrap();
        let solved = assembly.solve().unwrap();
        let pose = solved.poses["shaft"];
        assert!(close(pose.translation, [0.0, 0.0, 0.0], 1e-9), "{pose:?}");
        let text = serde_json::to_string(&solved).unwrap();
        let back: Solution = serde_json::from_str(&text).unwrap();
        assert_eq!(back.poses.len(), 2);
    }

    #[test]
    fn roots_are_fixed_at_the_pose_they_declare() {
        let assembly = Assembly {
            parts: vec![Part {
                id: "base".into(),
                parent: None,
                pose: Pose::from_translation([1.0, 2.0, 3.0]).unwrap(),
            }],
            mates: Vec::new(),
        };
        let solved = assembly.solve().unwrap();
        assert!(close(
            solved.poses["base"].translation,
            [1.0, 2.0, 3.0],
            0.0
        ));
    }
}
