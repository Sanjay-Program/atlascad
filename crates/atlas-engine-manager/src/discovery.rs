//! Path and executable discovery for local solvers.

use crate::installation::InstallationGuide;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Detailed discovery and deployment report for an engineering engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineDiscoveryReport {
    pub engine_id: String,
    pub name: String,
    /// "native", "installed", "source_acquired" or "not_installed". A registered engine that
    /// nothing can run is `not_installed`, never "available".
    pub status: String,
    pub executable_path: Option<String>,
    pub source_path: Option<String>,
    pub guide: Option<InstallationGuide>,
}

pub struct EngineDiscovery;

impl EngineDiscovery {
    /// Probe standard system directories and PATH for a solver executable.
    pub fn find_executable(name: &str) -> Option<PathBuf> {
        let standard_paths = [
            "/usr/bin",
            "/usr/local/bin",
            "/opt/bin",
            "/opt/openfoam11/bin",
            "/opt/openfoam/bin",
            "/home/linuxbrew/.linuxbrew/bin",
            "third_party/bin",
        ];

        for base in standard_paths {
            let p = Path::new(base).join(name);
            if p.exists() {
                return Some(p);
            }
        }

        // Check PATH environment variable
        if let Ok(path_var) = std::env::var("PATH") {
            for entry in std::env::split_paths(&path_var) {
                let candidate = entry.join(name);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }

        None
    }

    /// Executable reported by a binary adapter's own discovery.
    ///
    /// The adapters honour their `ATLAS_*` overrides, so a binary installed somewhere other than
    /// `/usr/bin` runs benchmarks while a PATH-only search here called it missing. Discovery has to
    /// ask the same question the adapter asks.
    fn binary_adapter(engine_id: &str) -> Option<PathBuf> {
        match engine_id {
            "calculix" => crate::calculix::discover_executable(),
            "gmsh" => crate::gmsh::discover_executable(),
            "ngspice" => crate::ngspice::discover_executable(),
            "openfoam" => crate::openfoam::available().map(|(executable, _version)| executable),
            "su2" => crate::su2::available().map(|(executable, _version)| executable),
            "energyplus" => crate::energyplus::available().map(|(executable, _version)| executable),
            "openvsp" => crate::openvsp::available().map(|(executable, _version)| executable),
            "kicad" => crate::kicad::available().map(|(executable, _version)| executable),
            "dwsim" => crate::dwsim::available().map(|(executable, _version)| executable),
            _ => None,
        }
    }

    /// Interpreter for a Python-library engine whose adapter can import its module.
    fn library_interpreter(engine_id: &str) -> Option<PathBuf> {
        let (python, _version) = match engine_id {
            "pandapower" => crate::pandapower::available()?,
            "cantera" => crate::cantera::available()?,
            "opensees" => crate::opensees::available()?,
            "rdkit" => crate::rdkit::available()?,
            "mujoco" => crate::mujoco::available()?,
            "epanet" => crate::epanet::available()?,
            "ifcopenshell" => crate::ifcopenshell::available()?,
            "occt" => crate::occt::available()?,
            "modflow" => crate::modflow::available()?,
            "opendss" => crate::opendss::available()?,
            "swmm" => crate::swmm::available()?,
            "jsbsim" => crate::jsbsim::available()?,
            _ => return None,
        };
        Some(python)
    }

    /// Discover installation, local source, and adapter readiness for every registered engine.
    ///
    /// The registry decides which engines exist: walking the installation guides instead dropped
    /// SWMM and MODFLOW, which are registered but had no guide, and reported two guides for
    /// engines nothing registers.
    pub fn discover_all() -> Vec<EngineDiscoveryReport> {
        let guides = InstallationGuide::all();
        let mut engines = cad_engineering::engine::EngineRegistry::new().list();
        engines.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        let mut reports = Vec::with_capacity(engines.len());

        for engine in engines {
            let engine_id = engine.id.as_str().to_string();
            let name = engine.name.clone();
            let guide = guides
                .iter()
                .find(|guide| guide.engine_id == engine_id)
                .cloned();

            // 1. Check if native in-process
            if matches!(engine_id.as_str(), "truck" | "cad-cae" | "cad-cam") {
                reports.push(EngineDiscoveryReport {
                    engine_id,
                    name,
                    status: "native".to_string(),
                    executable_path: None,
                    source_path: None,
                    guide,
                });
                continue;
            }

            // 2. Library engines are installed when their module imports from ATLAS_PYTHON.
            if let Some(python) = Self::library_interpreter(&engine_id) {
                reports.push(EngineDiscoveryReport {
                    engine_id,
                    name,
                    status: "installed".to_string(),
                    executable_path: Some(python.display().to_string()),
                    source_path: None,
                    guide,
                });
                continue;
            }

            // 3. Ask each binary adapter where its executable is. OpenFOAM is a whole
            // installation rather than one binary, and the others accept an `ATLAS_*` override,
            // so a PATH-only search would disagree with the adapters that can actually run.
            if let Some(executable) = Self::binary_adapter(&engine_id) {
                reports.push(EngineDiscoveryReport {
                    engine_id,
                    name,
                    status: "installed".to_string(),
                    executable_path: Some(executable.display().to_string()),
                    source_path: None,
                    guide,
                });
                continue;
            }

            // 4. Check for binary on system
            let exe_name = match engine_id.as_str() {
                "calculix" => "ccx",
                "gmsh" => "gmsh",
                "su2" => "SU2_CFD",
                "ngspice" => "ngspice",
                "kicad" => "kicad-cli",
                "dwsim" => "dotnet",
                "ifcopenshell" => "IfcConvert",
                "energyplus" => "energyplus",
                "opensees" => "OpenSees",
                "epanet" => "epanet",
                "modflow" => "mf6",
                "openvsp" => "vsp",
                "solvespace" => "solvespace",
                "swmm" => "swmm5",
                other => other,
            };

            let exe_path = Self::find_executable(exe_name);

            // 5. Check for downloaded source directory in third_party/sources/<engine_id>
            let source_dir = Path::new("third_party/sources").join(&engine_id);
            let has_source = source_dir.exists() && source_dir.is_dir();

            let (status, exe_str, src_str) = match (exe_path, has_source) {
                (Some(p), true) => (
                    "installed".to_string(),
                    Some(p.display().to_string()),
                    Some(source_dir.display().to_string()),
                ),
                (Some(p), false) => ("installed".to_string(), Some(p.display().to_string()), None),
                (None, true) => (
                    "source_acquired".to_string(),
                    None,
                    Some(source_dir.display().to_string()),
                ),
                (None, false) => ("not_installed".to_string(), None, None),
            };

            reports.push(EngineDiscoveryReport {
                engine_id,
                name,
                status,
                executable_path: exe_str,
                source_path: src_str,
                guide,
            });
        }

        reports
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Discovery must agree with the binary adapters too. `ccx`, `gmsh` and `ngspice` were found
    /// by their adapters through `ATLAS_*` while discovery, which only walked `PATH`, reported them
    /// `not_installed`, so the discovery endpoint contradicted every benchmark that ran.
    #[test]
    fn discovery_agrees_with_every_binary_adapter() {
        let probes: [(&str, bool); 9] = [
            ("calculix", crate::calculix::discover_executable().is_some()),
            ("gmsh", crate::gmsh::discover_executable().is_some()),
            ("ngspice", crate::ngspice::discover_executable().is_some()),
            ("openfoam", crate::openfoam::available().is_some()),
            ("su2", crate::su2::available().is_some()),
            ("energyplus", crate::energyplus::available().is_some()),
            ("openvsp", crate::openvsp::available().is_some()),
            ("kicad", crate::kicad::available().is_some()),
            ("dwsim", crate::dwsim::available().is_some()),
        ];
        let reports = EngineDiscovery::discover_all();
        for (engine_id, available) in probes {
            let matches: Vec<&EngineDiscoveryReport> = reports
                .iter()
                .filter(|report| report.engine_id == engine_id)
                .collect();
            assert_eq!(matches.len(), 1, "{engine_id} needs one report");
            let report = matches[0];
            assert_eq!(
                report.status == "installed",
                available,
                "{engine_id}: the adapter reports {available}, discovery says {}",
                report.status
            );
            if available {
                assert!(report.executable_path.is_some(), "{engine_id}");
            }
        }
    }

    /// Discovery must agree with the adapters. Four library engines were runnable while discovery
    /// still reported them missing, because only the first three were wired into
    /// `library_interpreter`.
    #[test]
    fn discovery_agrees_with_every_library_adapter() {
        let probes: [(&str, bool); 13] = [
            ("pandapower", crate::pandapower::available().is_some()),
            ("cantera", crate::cantera::available().is_some()),
            ("opensees", crate::opensees::available().is_some()),
            ("rdkit", crate::rdkit::available().is_some()),
            ("mujoco", crate::mujoco::available().is_some()),
            ("epanet", crate::epanet::available().is_some()),
            ("ifcopenshell", crate::ifcopenshell::available().is_some()),
            ("occt", crate::occt::available().is_some()),
            ("modflow", crate::modflow::available().is_some()),
            ("opendss", crate::opendss::available().is_some()),
            ("swmm", crate::swmm::available().is_some()),
            ("jsbsim", crate::jsbsim::available().is_some()),
            ("openfoam", crate::openfoam::available().is_some()),
        ];
        let reports = EngineDiscovery::discover_all();
        for (engine_id, available) in probes {
            let matches: Vec<&EngineDiscoveryReport> = reports
                .iter()
                .filter(|report| report.engine_id == engine_id)
                .collect();
            assert_eq!(
                matches.len(),
                1,
                "{engine_id} must have exactly one discovery report"
            );
            let report = matches[0];
            if available {
                assert_eq!(
                    report.status, "installed",
                    "{engine_id} is importable but discovery says {}",
                    report.status
                );
                assert!(report.executable_path.is_some(), "{engine_id}");
            } else {
                assert_ne!(
                    report.status, "installed",
                    "{engine_id} is not importable but discovery calls it installed"
                );
            }
        }
    }
}
