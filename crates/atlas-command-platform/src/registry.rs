//! Command registry and discovery engine for AtlasCAD.

use crate::error::CommandError;
use crate::schema::{
    ArgumentType, CommandCategory, CommandPermission, CommandSchema, ValidationRule,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutedCommandRecord {
    pub execution_id: String,
    pub command_id: String,
    pub caller_identity: String,
    pub arguments: serde_json::Value,
    pub status: String,
    pub execution_time_ms: u64,
    pub timestamp_epoch_ms: u64,
    pub audit_hash: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommandFilter {
    pub category: Option<CommandCategory>,
    pub required_permission: Option<CommandPermission>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommandRegistry {
    commands: BTreeMap<String, CommandSchema>,
    history: Vec<ExecutedCommandRecord>,
}

impl CommandRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            commands: BTreeMap::new(),
            history: Vec::new(),
        }
    }

    pub fn register(&mut self, schema: CommandSchema) -> Result<(), CommandError> {
        let id = schema.id.clone();
        if self.commands.contains_key(&id) {
            return Err(CommandError::Internal(format!(
                "Command '{id}' already registered"
            )));
        }
        self.commands.insert(id, schema);
        Ok(())
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&CommandSchema> {
        self.commands.get(id)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    #[must_use]
    pub fn discover(&self, filter: Option<&CommandFilter>) -> Vec<CommandSchema> {
        self.commands
            .values()
            .filter(|cmd| {
                if let Some(f) = filter {
                    if f.category.is_some_and(|cat| cmd.category != cat) {
                        return false;
                    }
                    if f.required_permission
                        .is_some_and(|perm| !cmd.required_permissions.contains(&perm))
                    {
                        return false;
                    }
                    if let Some(ref q) = f.query {
                        let query = q.to_lowercase();
                        if !cmd.id.to_lowercase().contains(&query)
                            && !cmd.name.to_lowercase().contains(&query)
                            && !cmd.description.to_lowercase().contains(&query)
                        {
                            return false;
                        }
                    }
                }
                true
            })
            .cloned()
            .collect()
    }

    /// Fill in the defaults a command declares for arguments the caller omitted.
    ///
    /// The registry is the single source of these defaults: an executor reading `rate_constant_k`
    /// gets the 0.05 the schema advertises, rather than `None` and a refusal that contradicts the
    /// published contract.
    pub fn resolve_arguments(
        &self,
        command_id: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, CommandError> {
        let schema = self
            .commands
            .get(command_id)
            .ok_or_else(|| CommandError::CommandNotFound(command_id.to_string()))?;
        let mut resolved = args.as_object().cloned().ok_or_else(|| {
            CommandError::ValidationFailed("Command arguments must be a JSON object".to_string())
        })?;
        for argument in &schema.arguments {
            if !resolved.contains_key(&argument.name)
                && let Some(default) = &argument.default_value
            {
                resolved.insert(argument.name.clone(), default.clone());
            }
        }
        Ok(serde_json::Value::Object(resolved))
    }

    pub fn validate_call(
        &self,
        command_id: &str,
        args: &serde_json::Value,
        caller_permissions: &[CommandPermission],
    ) -> Result<&CommandSchema, CommandError> {
        let schema = self
            .commands
            .get(command_id)
            .ok_or_else(|| CommandError::CommandNotFound(command_id.to_string()))?;

        // Check permissions
        for req_perm in &schema.required_permissions {
            if !caller_permissions.contains(req_perm)
                && !caller_permissions.contains(&CommandPermission::Admin)
            {
                return Err(CommandError::PermissionDenied {
                    required: req_perm.as_str().to_string(),
                    held: format!("{caller_permissions:?}"),
                });
            }
        }

        // Validate arguments
        let args_obj = args.as_object().ok_or_else(|| {
            CommandError::ValidationFailed("Command arguments must be a JSON object".to_string())
        })?;

        for arg_def in &schema.arguments {
            match args_obj.get(&arg_def.name) {
                Some(val) if !val.is_null() => {
                    Self::validate_arg_type(arg_def, val)?;
                    Self::validate_arg_rules(arg_def, val)?;
                }
                _ => {
                    if arg_def.required && arg_def.default_value.is_none() {
                        return Err(CommandError::MissingRequiredArgument(arg_def.name.clone()));
                    }
                }
            }
        }

        Ok(schema)
    }

    fn validate_arg_type(
        def: &crate::schema::CommandArgument,
        val: &serde_json::Value,
    ) -> Result<(), CommandError> {
        let valid = match def.arg_type {
            ArgumentType::String => val.is_string(),
            ArgumentType::Number => val.is_number(),
            ArgumentType::Integer => {
                val.is_i64() || (val.is_f64() && val.as_f64().is_some_and(|f| f.fract() == 0.0))
            }
            ArgumentType::Boolean => val.is_boolean(),
            ArgumentType::Array => val.is_array(),
            ArgumentType::Object => val.is_object(),
        };

        if !valid {
            return Err(CommandError::InvalidArgument {
                name: def.name.clone(),
                reason: format!("Expected {:?}, received {:?}", def.arg_type, val),
            });
        }
        Ok(())
    }

    fn validate_arg_rules(
        def: &crate::schema::CommandArgument,
        val: &serde_json::Value,
    ) -> Result<(), CommandError> {
        for rule in &def.validation_rules {
            match rule {
                ValidationRule::Min(min) => {
                    if let Some(num) = val.as_f64().filter(|&n| n < *min) {
                        return Err(CommandError::InvalidArgument {
                            name: def.name.clone(),
                            reason: format!("Value {num} is below minimum {min}"),
                        });
                    }
                }
                ValidationRule::Max(max) => {
                    if let Some(num) = val.as_f64().filter(|&n| n > *max) {
                        return Err(CommandError::InvalidArgument {
                            name: def.name.clone(),
                            reason: format!("Value {num} exceeds maximum {max}"),
                        });
                    }
                }
                ValidationRule::NonEmpty => {
                    if let Some(s) = val.as_str() {
                        if s.trim().is_empty() {
                            return Err(CommandError::InvalidArgument {
                                name: def.name.clone(),
                                reason: "String must not be empty".to_string(),
                            });
                        }
                    } else if let Some(_arr) = val.as_array().filter(|a| a.is_empty()) {
                        return Err(CommandError::InvalidArgument {
                            name: def.name.clone(),
                            reason: "Array must not be empty".to_string(),
                        });
                    }
                }
                ValidationRule::AllowedValues(allowed) => {
                    if let Some(s) = val.as_str().filter(|s| !allowed.iter().any(|a| a == *s)) {
                        return Err(CommandError::InvalidArgument {
                            name: def.name.clone(),
                            reason: format!("Value '{s}' is not one of allowed: {allowed:?}"),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    pub fn record_execution(&mut self, record: ExecutedCommandRecord) {
        self.history.push(record);
    }

    #[must_use]
    pub fn history(&self, limit: usize) -> &[ExecutedCommandRecord] {
        let total = self.history.len();
        if total <= limit {
            &self.history[..]
        } else {
            &self.history[total - limit..]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::CommandArgument;

    fn registry_with_defaults() -> CommandRegistry {
        let mut registry = CommandRegistry::new();
        assert!(
            registry
                .register(
                    CommandSchema::new(
                        "test.solve",
                        "Solve",
                        "test command",
                        CommandCategory::Simulation,
                    )
                    .with_argument(CommandArgument {
                        name: "rate_constant_k".into(),
                        arg_type: ArgumentType::Number,
                        description: "rate constant".into(),
                        required: false,
                        default_value: Some(serde_json::json!(0.05)),
                        validation_rules: vec![],
                    })
                    .with_argument(CommandArgument {
                        name: "initial_concentration_m".into(),
                        arg_type: ArgumentType::Number,
                        description: "initial concentration".into(),
                        required: true,
                        default_value: None,
                        validation_rules: vec![],
                    }),
                )
                .is_ok(),
            "the test command must register"
        );
        registry
    }

    #[test]
    fn resolve_arguments_fills_declared_defaults() {
        let registry = registry_with_defaults();
        let resolved = registry.resolve_arguments(
            "test.solve",
            &serde_json::json!({"initial_concentration_m": 2.0}),
        );
        assert!(
            resolved.is_ok(),
            "resolve must accept a declared argument set"
        );
        let Ok(resolved) = resolved else { return };
        assert_eq!(resolved["rate_constant_k"], serde_json::json!(0.05));
        assert_eq!(resolved["initial_concentration_m"], serde_json::json!(2.0));
    }

    #[test]
    fn resolve_arguments_keeps_caller_values() {
        let registry = registry_with_defaults();
        let resolved = registry.resolve_arguments(
            "test.solve",
            &serde_json::json!({"initial_concentration_m": 2.0, "rate_constant_k": 0.2}),
        );
        assert!(
            resolved.is_ok(),
            "resolve must accept a declared argument set"
        );
        let Ok(resolved) = resolved else { return };
        assert_eq!(resolved["rate_constant_k"], serde_json::json!(0.2));
    }

    #[test]
    fn resolve_arguments_refuses_unknown_command_and_non_object() {
        let registry = registry_with_defaults();
        assert!(
            registry
                .resolve_arguments("test.missing", &serde_json::json!({}))
                .is_err()
        );
        assert!(
            registry
                .resolve_arguments("test.solve", &serde_json::json!([1]))
                .is_err()
        );
    }
}
