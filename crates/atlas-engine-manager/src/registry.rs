//! High-level engine manager delegating to the unified registry.

use crate::configuration::EngineConfig;
use atlas_core::error::CoreError;
use cad_engineering::engine::{
    EngineHealthReport, EngineId, EngineInfo, EngineJobRequest, EngineJobResult, EngineRegistry,
};
use std::collections::HashMap;

/// Global orchestrator managing all 24 engineering engines.
#[derive(Debug, Clone)]
pub struct EngineManager {
    registry: EngineRegistry,
    configs: HashMap<EngineId, EngineConfig>,
}

impl Default for EngineManager {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineManager {
    pub fn new() -> Self {
        Self {
            registry: EngineRegistry::new(),
            configs: HashMap::new(),
        }
    }

    /// List all registered engines.
    pub fn list_engines(&self) -> Vec<EngineInfo> {
        self.registry.list()
    }

    /// Retrieve an engine by ID.
    pub fn get_engine(&self, id: &EngineId) -> Option<&EngineInfo> {
        self.registry.get(id)
    }

    /// Test diagnostic health of an engine.
    pub fn test_health(&self, id: &EngineId) -> EngineHealthReport {
        self.registry.test_health(id)
    }

    /// Execute a solver job through the same dispatcher the HTTP layer uses.
    ///
    /// Routing both callers through [`crate::execution::execute`] keeps one answer to "what can
    /// run": an engine with a job adapter runs, and the rest refuse with their supported types
    /// rather than a generic failure.
    pub fn execute_job(&self, req: &EngineJobRequest) -> Result<EngineJobResult, CoreError> {
        crate::execution::execute(req)
            .map_err(|error| CoreError::OperationFailed(error.to_string()))
    }

    /// Configure resource ceilings for an engine.
    pub fn configure_engine(&mut self, id: EngineId, config: EngineConfig) {
        self.configs.insert(id, config);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_engine_manager_orchestration() -> Result<(), Box<dyn std::error::Error>> {
        let mgr = EngineManager::new();
        let engines = mgr.list_engines();
        assert_eq!(engines.len(), 24);

        let ccx_id = EngineId::new("calculix");
        let health = mgr.test_health(&ccx_id);
        // The bare registry only carries metadata, so it does not probe the solver: registration
        // is not availability. The studio's `/api/engines/health` reports the detected binary.
        assert!(!health.healthy);
        assert!(health.message.contains("no job can run"));

        // CalculiX has a deck adapter, so its refusal names that job type rather than claiming no
        // adapter exists.
        let req = EngineJobRequest {
            job_id: "test-job-1".to_string(),
            engine_id: ccx_id,
            job_type: Some("static_fea".to_string()),
            model_revision: 1,
            parameters: serde_json::json!({}),
            timeout_seconds: 30,
        };
        let error = match mgr.execute_job(&req) {
            Ok(_) => return Err("an unsupported job type must fail".into()),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains(crate::execution::CALCULIX_JOB_TYPE),
            "{error}"
        );

        // An engine with no deck entry point still refuses with the generic message.
        let openfoam = EngineJobRequest {
            job_id: "test-job-2".to_string(),
            engine_id: EngineId::new("openfoam"),
            job_type: Some("steady_state".to_string()),
            model_revision: 1,
            parameters: serde_json::json!({}),
            timeout_seconds: 30,
        };
        let error = match mgr.execute_job(&openfoam) {
            Ok(_) => return Err("a job without an adapter must fail".into()),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("no execution adapter"),
            "{error}"
        );
        Ok(())
    }
}
