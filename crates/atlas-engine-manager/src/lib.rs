//! # atlas-engine-manager
//!
//! Unified multi-engine orchestration, discovery, health testing, resource ceilings,
//! and job dispatching across 24 specialist open-source engineering engines.
//!
//! Twenty-one engines have real adapters that run an installed solver and parse its own output,
//! in a
//! separate process: CalculiX (and the document solve built on the Gmsh mesh), ngspice, Gmsh,
//! pandapower, Cantera, OpenSees, RDKit, MuJoCo, EPANET, IfcOpenShell, OCCT, MODFLOW, OpenDSS,
//! SWMM, JSBSim, OpenFOAM, SU2, EnergyPlus, OpenVSP, KiCad, DWSIM. Job execution is a separate
//! matter: `/api/engines/run` is not implemented and says so, which is
//! what the HTTP layer reports.

pub mod adapters;
pub mod calculix;
pub mod cantera;
pub mod capability;
pub mod configuration;
pub mod discovery;
pub mod dwsim;
pub mod energyplus;
pub mod epanet;
pub mod gmsh;
pub mod health;
pub mod ifcopenshell;
pub mod installation;
pub mod jsbsim;
pub mod kicad;
pub mod modflow;
pub mod mujoco;
pub mod ngspice;
pub mod occt;
pub mod opendss;
pub mod openfoam;
pub mod opensees;
pub mod openvsp;
pub mod pandapower;
mod process;
pub mod python;
pub mod rdkit;
pub mod registry;
pub mod su2;
pub mod swmm;
pub mod versioning;

pub mod prelude {
    pub use crate::adapters::EngineAdapter;
    pub use crate::capability::SolverCapability;
    pub use crate::configuration::EngineConfig;
    pub use crate::discovery::{EngineDiscovery, EngineDiscoveryReport};
    pub use crate::installation::InstallationGuide;
    pub use crate::registry::EngineManager;
    pub use cad_engineering::engine::{
        EngineCapability, EngineDiscipline, EngineHealthReport, EngineId, EngineInfo,
        EngineJobRequest, EngineJobResult, ExecutionModel, LicenseTier,
    };
}
