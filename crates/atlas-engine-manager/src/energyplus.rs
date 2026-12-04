//! Real EnergyPlus benchmark adapter, running `energyplus`.
//!
//! EnergyPlus is a whole-building energy simulator. This adapter writes a one-zone case whose
//! steady-state answer is fixed by hand rather than by the solver: a 5 × 5 × 3 m box whose six
//! faces all share one construction, a *fixed* inside film coefficient, and a fixed outside film
//! coefficient and temperature. With every face identical and no solar or radiation asymmetry, the
//! surface temperatures are uniform, the long-wave exchange cancels, and the zone cooling load has
//! a closed form:
//!
//! ```text
//! U   = 1 / (1 / h_in + R + 1 / h_out)
//! Q   = G + A_total · U · (T_outside − T_setpoint)
//! ```
//!
//! EnergyPlus computes the same number through its full conduction, convection and radiation
//! solution, so the benchmark compares its reported ideal-loads cooling rate with that expression.
//! The last hour of a 24 h constant design day is sampled, by which point the 1.1 MJ/K envelope has
//! reached the steady state to within a fraction of a percent.
//!
//! Discovery: `ATLAS_ENERGYPLUS` names the installation directory (the one holding `energyplus`),
//! the binary itself, or `energyplus` on `PATH`.

use crate::process::{output_with_timeout, provenance};
use serde::Serialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Zone edge lengths, in metres.
const ZONE_X_M: f64 = 5.0;
const ZONE_Y_M: f64 = 5.0;
const ZONE_Z_M: f64 = 3.0;
/// Thermal resistance of the single wall layer, in m²·K/W: 50 mm at 0.05 W/(m·K).
const WALL_RESISTANCE: f64 = 1.0;
const WALL_THICKNESS_M: f64 = 0.05;
const WALL_CONDUCTIVITY: f64 = 0.05;
/// Inside and outside film coefficients, in W/(m²·K). Both are inputs, not correlations, so the
/// closed-form solution does not depend on any EnergyPlus convection model.
const INSIDE_FILM: f64 = 3.0;
const OUTSIDE_FILM: f64 = 25.0;
/// Constant outside temperature and zone cooling setpoint, in °C.
const OUTSIDE_TEMPERATURE_C: f64 = 35.0;
const SETPOINT_C: f64 = 24.0;
/// Sensible gain inside the zone, in watts.
const INTERNAL_GAIN_W: f64 = 500.0;
const TIMESTEPS_PER_HOUR: u32 = 4;

/// Verified result of one real EnergyPlus run.
#[derive(Debug, Clone, Serialize)]
pub struct EnergyPlusBenchmark {
    /// EnergyPlus release, read from the simulator's own version banner.
    pub solver_version: String,
    /// The `energyplus` executable that was run.
    pub executable: String,
    pub zone_volume_m3: f64,
    pub envelope_area_m2: f64,
    /// `1 / (1/h_in + R + 1/h_out)`, in W/(m²·K).
    pub wall_u_value: f64,
    pub inside_film_coefficient: f64,
    pub outside_film_coefficient: f64,
    pub wall_resistance: f64,
    pub outside_temperature_c: f64,
    pub setpoint_c: f64,
    pub internal_gain_w: f64,
    /// `G + A·U·(T_out − T_set)`, the steady-state cooling load.
    pub exact_cooling_rate_w: f64,
    /// EnergyPlus's reported ideal-loads total cooling rate in the last hour.
    pub simulated_cooling_rate_w: f64,
    /// Zone mean air temperature EnergyPlus reported for that hour, in °C.
    pub simulated_zone_temperature_c: f64,
    /// `|simulated − exact|` as a percentage of the exact rate.
    pub error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over the case file and the sampled outputs.
    pub provenance_hash: String,
}

/// The `energyplus` executable, when an installation is present.
#[must_use]
pub fn discover_executable() -> Option<PathBuf> {
    if let Ok(configured) = env::var("ATLAS_ENERGYPLUS") {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
        let binary = path.join("energyplus");
        if binary.is_file() {
            return Some(binary);
        }
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|directory| directory.join("energyplus"))
        .find(|candidate| candidate.is_file())
}

/// The `energyplus` executable and its release, when the simulator answers.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let executable = discover_executable()?;
    let version = solver_version(&executable).ok()?;
    Some((executable, version))
}

/// Detected EnergyPlus release, or an error naming the missing installation.
pub fn probe_version() -> Result<String, String> {
    let executable = discover_executable()
        .ok_or("EnergyPlus is not installed: put energyplus on PATH or set ATLAS_ENERGYPLUS")?;
    solver_version(&executable)
}

/// The release from `energyplus --version`, which prints
/// `EnergyPlus, Version 26.2.0-4bd7a1f26f`.
fn solver_version(executable: &Path) -> Result<String, String> {
    let mut command = Command::new(executable);
    command.arg("--version");
    let outcome = output_with_timeout(command, Duration::from_secs(30))?;
    let text = String::from_utf8_lossy(&outcome.stdout);
    let release = text
        .split("Version")
        .nth(1)
        .map(str::trim)
        .filter(|token| token.starts_with(|character: char| character.is_ascii_digit()))
        .map(str::to_string)
        .ok_or_else(|| format!("cannot read the EnergyPlus release from: {}", text.trim()))?;
    Ok(release)
}

/// Total area of the six faces of the test box, in m².
fn envelope_area() -> f64 {
    2.0 * ZONE_X_M * ZONE_Y_M + 2.0 * (ZONE_X_M + ZONE_Y_M) * ZONE_Z_M
}

/// Overall heat-transfer coefficient of the test wall, in W/(m²·K).
fn wall_u_value() -> f64 {
    1.0 / (1.0 / INSIDE_FILM + WALL_RESISTANCE + 1.0 / OUTSIDE_FILM)
}

/// The closed-form steady-state cooling load, in watts.
///
/// Every face shares the same construction and sees the same outside temperature, so each face
/// conducts `U · (T_out − T_in)` per unit area and the zone air balance gives
/// `Q = G + ΣA·U·(T_out − T_in)`. No term here comes from EnergyPlus.
#[must_use]
pub fn exact_cooling_rate() -> f64 {
    INTERNAL_GAIN_W + envelope_area() * wall_u_value() * (OUTSIDE_TEMPERATURE_C - SETPOINT_C)
}

/// One face of the box: name, surface type and four counterclockwise vertices seen from outside.
struct Face {
    name: &'static str,
    surface_type: &'static str,
    vertices: [(f64, f64, f64); 4],
}

/// The six faces of the box, in metres, with outward-facing winding.
fn faces() -> Vec<Face> {
    let (x, y, z) = (ZONE_X_M, ZONE_Y_M, ZONE_Z_M);
    vec![
        Face {
            name: "Floor",
            surface_type: "Floor",
            vertices: [(0.0, 0.0, 0.0), (0.0, y, 0.0), (x, y, 0.0), (x, 0.0, 0.0)],
        },
        Face {
            name: "Roof",
            surface_type: "Roof",
            vertices: [(0.0, 0.0, z), (x, 0.0, z), (x, y, z), (0.0, y, z)],
        },
        Face {
            name: "South Wall",
            surface_type: "Wall",
            vertices: [(0.0, 0.0, 0.0), (x, 0.0, 0.0), (x, 0.0, z), (0.0, 0.0, z)],
        },
        Face {
            name: "North Wall",
            surface_type: "Wall",
            vertices: [(0.0, y, 0.0), (0.0, y, z), (x, y, z), (x, y, 0.0)],
        },
        Face {
            name: "East Wall",
            surface_type: "Wall",
            vertices: [(x, 0.0, 0.0), (x, y, 0.0), (x, y, z), (x, 0.0, z)],
        },
        Face {
            name: "West Wall",
            surface_type: "Wall",
            vertices: [(0.0, 0.0, 0.0), (0.0, 0.0, z), (0.0, y, z), (0.0, y, 0.0)],
        },
    ]
}

/// EnergyPlus's input is JSON (`epJSON`), whose field names are explicit. The IDD's own field
/// order changed between releases — the space name appeared, the ideal-loads setpoints went away —
/// so positional IDF text breaks on upgrade, while this file keeps working as long as the schema
/// accepts the named fields.
fn case_text() -> String {
    let mut surfaces = Vec::new();
    let mut convection = Vec::new();
    for face in faces() {
        let vertices: Vec<String> = face
            .vertices
            .iter()
            .map(|(x, y, z)| {
                format!(
                    "{{\"vertex_x_coordinate\": {x:.6}, \"vertex_y_coordinate\": {y:.6}, \
                     \"vertex_z_coordinate\": {z:.6}}}"
                )
            })
            .collect();
        surfaces.push(format!(
            r#""{name}": {{
      "surface_type": "{surface_type}",
      "construction_name": "Atlas Wall",
      "zone_name": "Box",
      "outside_boundary_condition": "OtherSideCoefficients",
      "outside_boundary_condition_object": "Fixed Outside",
      "sun_exposure": "NoSun",
      "wind_exposure": "NoWind",
      "vertices": [{vertices}]
    }}"#,
            name = face.name,
            surface_type = face.surface_type,
            vertices = vertices.join(", ")
        ));
        convection.push(format!(
            r#""{name}": {{
      "surface_name": "{name}",
      "convection_coefficient_1_location": "Inside",
      "convection_coefficient_1_type": "Value",
      "convection_coefficient_1": {INSIDE_FILM}
    }}"#,
            name = face.name
        ));
    }
    let surfaces = surfaces.join(",\n    ");
    let convection = convection.join(",\n    ");

    format!(
        r#"{{
  "Version": {{"Version 1": {{"version_identifier": "26.2"}}}},
  "SimulationControl": {{
    "SimulationControl 1": {{
      "do_zone_sizing_calculation": "No",
      "do_system_sizing_calculation": "No",
      "do_plant_sizing_calculation": "No",
      "run_simulation_for_sizing_periods": "Yes",
      "run_simulation_for_weather_file_run_periods": "No"
    }}
  }},
  "Timestep": {{"Timestep 1": {{"number_of_timesteps_per_hour": {TIMESTEPS_PER_HOUR}}}}},
  "Site:Location": {{
    "Atlas Site": {{"latitude": 0.0, "longitude": 0.0, "time_zone": 0.0, "elevation": 0.0}}
  }},
  "Building": {{
    "Atlas Box": {{
      "north_axis": 0.0,
      "terrain": "Suburbs",
      "loads_convergence_tolerance_value": 0.04,
      "temperature_convergence_tolerance_value": 0.4,
      "solar_distribution": "FullExterior",
      "maximum_number_of_warmup_days": 25,
      "minimum_number_of_warmup_days": 6
    }}
  }},
  "GlobalGeometryRules": {{
    "GlobalGeometryRules 1": {{
      "starting_vertex_position": "UpperLeftCorner",
      "vertex_entry_direction": "Counterclockwise",
      "coordinate_system": "Relative"
    }}
  }},
  "SizingPeriod:DesignDay": {{
    "Atlas Constant Day": {{
      "month": 7,
      "day_of_month": 21,
      "day_type": "SummerDesignDay",
      "maximum_dry_bulb_temperature": {OUTSIDE_TEMPERATURE_C},
      "daily_dry_bulb_temperature_range": 0.0,
      "humidity_condition_type": "WetBulb",
      "wetbulb_or_dewpoint_at_maximum_dry_bulb": 23.9,
      "barometric_pressure": 101325.0,
      "wind_speed": 0.0,
      "wind_direction": 0.0,
      "rain_indicator": "No",
      "snow_indicator": "No",
      "daylight_saving_time_indicator": "No",
      "solar_model_indicator": "ASHRAEClearSky",
      "ashrae_clear_sky_optical_depth_for_beam_irradiance_taub": 0.0,
      "ashrae_clear_sky_optical_depth_for_diffuse_irradiance_taud": 0.0,
      "sky_clearness": 0.0
    }}
  }},
  "Zone": {{
    "Box": {{
      "direction_of_relative_north": 0.0,
      "x_origin": 0.0,
      "y_origin": 0.0,
      "z_origin": 0.0,
      "type": 1,
      "multiplier": 1
    }}
  }},
  "Material": {{
    "Insulation": {{
      "roughness": "MediumRough",
      "thickness": {WALL_THICKNESS_M},
      "conductivity": {WALL_CONDUCTIVITY},
      "density": 200.0,
      "specific_heat": 1000.0,
      "thermal_absorptance": 0.9,
      "solar_absorptance": 0.7,
      "visible_absorptance": 0.7
    }}
  }},
  "Construction": {{"Atlas Wall": {{"outside_layer": "Insulation"}}}},
  "BuildingSurface:Detailed": {{
    {surfaces}
  }},
  "SurfaceProperty:OtherSideCoefficients": {{
    "Fixed Outside": {{
      "combined_convective_radiative_film_coefficient": {OUTSIDE_FILM},
      "constant_temperature": {OUTSIDE_TEMPERATURE_C},
      "constant_temperature_coefficient": 1.0,
      "external_dry_bulb_temperature_coefficient": 0.0,
      "ground_temperature_coefficient": 0.0,
      "wind_speed_coefficient": 0.0,
      "zone_air_temperature_coefficient": 0.0
    }}
  }},
  "SurfaceProperty:ConvectionCoefficients": {{
    {convection}
  }},
  "Schedule:Constant": {{
    "Always On": {{"hourly_value": 1.0}},
    "Cooling Setpoint": {{"hourly_value": {SETPOINT_C}}},
    "Thermostat Type": {{"hourly_value": 2.0}}
  }},
  "ThermostatSetpoint:SingleCooling": {{
    "Cooling Setpoint": {{"setpoint_temperature_schedule_name": "Cooling Setpoint"}}
  }},
  "ZoneControl:Thermostat": {{
    "Box Thermostat": {{
      "zone_or_zonelist_name": "Box",
      "control_type_schedule_name": "Thermostat Type",
      "control_1_object_type": "ThermostatSetpoint:SingleCooling",
      "control_1_name": "Cooling Setpoint"
    }}
  }},
  "ZoneHVAC:IdealLoadsAirSystem": {{
    "Ideal Loads": {{
      "availability_schedule_name": "Always On",
      "zone_supply_air_node_name": "Ideal Loads Inlet",
      "zone_exhaust_air_node_name": "Ideal Loads Exhaust",
      "maximum_heating_supply_air_temperature": 50.0,
      "minimum_cooling_supply_air_temperature": 13.0,
      "maximum_heating_supply_air_humidity_ratio": 0.0156,
      "minimum_cooling_supply_air_humidity_ratio": 0.0077,
      "heating_limit": "NoLimit",
      "maximum_heating_air_flow_rate": "Autosize",
      "maximum_sensible_heating_capacity": "Autosize",
      "cooling_limit": "NoLimit",
      "maximum_cooling_air_flow_rate": "Autosize",
      "maximum_total_cooling_capacity": "Autosize",
      "dehumidification_control_type": "ConstantSensibleHeatRatio",
      "cooling_sensible_heat_ratio": 0.75,
      "humidification_control_type": "None",
      "outdoor_air_economizer_type": "NoEconomizer",
      "heat_recovery_type": "None",
      "sensible_heat_recovery_effectiveness": 0.7,
      "latent_heat_recovery_effectiveness": 0.65
    }}
  }},
  "ZoneHVAC:EquipmentList": {{
    "Box Equipment": {{
      "load_distribution_scheme": "SequentialLoad",
      "equipment": [
        {{
          "zone_equipment_object_type": "ZoneHVAC:IdealLoadsAirSystem",
          "zone_equipment_name": "Ideal Loads",
          "zone_equipment_cooling_sequence": 1,
          "zone_equipment_heating_or_no_load_sequence": 1
        }}
      ]
    }}
  }},
  "ZoneHVAC:EquipmentConnections": {{
    "Box": {{
      "zone_name": "Box",
      "zone_conditioning_equipment_list_name": "Box Equipment",
      "zone_air_inlet_node_or_nodelist_name": "Ideal Loads Inlet",
      "zone_air_exhaust_node_or_nodelist_name": "Ideal Loads Exhaust",
      "zone_air_node_name": "Zone Air Node"
    }}
  }},
  "OtherEquipment": {{
    "Space Heater": {{
      "fuel_type": "None",
      "zone_or_zonelist_or_space_or_spacelist_name": "Box",
      "schedule_name": "Always On",
      "design_level_calculation_method": "EquipmentLevel",
      "design_level": {INTERNAL_GAIN_W},
      "fraction_latent": 0.0,
      "fraction_radiant": 0.0,
      "fraction_lost": 0.0,
      "carbon_dioxide_generation_rate": 0.0,
      "end_use_subcategory": "Gains"
    }}
  }},
  "Output:Variable": {{
    "Cooling Rate": {{
      "key_value": "*",
      "variable_name": "Zone Ideal Loads Zone Total Cooling Rate",
      "reporting_frequency": "Hourly"
    }},
    "Mean Air Temperature": {{
      "key_value": "*",
      "variable_name": "Zone Mean Air Temperature",
      "reporting_frequency": "Hourly"
    }},
    "Outdoor Drybulb": {{
      "key_value": "*",
      "variable_name": "Site Outdoor Air Drybulb Temperature",
      "reporting_frequency": "Hourly"
    }}
  }},
  "OutputControl:Files": {{
    "OutputControl:Files 1": {{
      "output_csv": "Yes",
      "output_mtr": "No",
      "output_eso": "No",
      "output_eio": "No",
      "output_tabular": "No",
      "output_sqlite": "No",
      "output_json": "No",
      "output_audit": "No",
      "output_zone_sizing": "No",
      "output_system_sizing": "No",
      "output_dxf": "No",
      "output_bnd": "No",
      "output_rdd": "No",
      "output_mdd": "No",
      "output_mtd": "No",
      "output_end": "Yes"
    }}
  }}
}}
"#
    )
}

/// The last row of `eplusout.csv`, with the cooling rate and zone temperature pulled out by column
/// name so a changed column order cannot silently compare the wrong numbers.
fn parse_last_hour(csv: &str) -> Result<(f64, f64), String> {
    let mut lines = csv.lines();
    let header = lines
        .next()
        .ok_or("EnergyPlus wrote an empty results file")?;
    let columns: Vec<&str> = header.split(',').map(str::trim).collect();
    let column = |needle: &str| {
        columns
            .iter()
            .position(|name| name.to_lowercase().contains(needle))
            .ok_or_else(|| format!("the results file has no {needle} column"))
    };
    let cooling = column("zone total cooling rate")?;
    let temperature = column("zone mean air temperature")?;
    let last = csv
        .lines()
        .last()
        .ok_or("EnergyPlus wrote a header but no results")?;
    let fields: Vec<&str> = last.split(',').map(str::trim).collect();
    let value = |index: usize| -> Result<f64, String> {
        fields
            .get(index)
            .ok_or_else(|| format!("the last results row has no field {index}"))?
            .parse::<f64>()
            .map_err(|error| format!("cannot parse the last results row: {error}"))
    };
    Ok((value(cooling)?, value(temperature)?))
}

/// Run the constant-temperature design day and compare the cooling load with the closed form.
pub fn run_steady_load_benchmark(timeout: Duration) -> Result<EnergyPlusBenchmark, String> {
    let (executable, version) = available()
        .ok_or("EnergyPlus is not installed: put energyplus on PATH or set ATLAS_ENERGYPLUS")?;
    let case = case_text();
    let started = Instant::now();
    let workspace = env::temp_dir().join(format!(
        "atlas-energyplus-{}-{}",
        std::process::id(),
        started.elapsed().as_nanos()
    ));
    fs::create_dir_all(&workspace)
        .map_err(|error| format!("cannot create the case directory: {error}"))?;
    fs::write(workspace.join("case.epJSON"), &case)
        .map_err(|error| format!("cannot write the case: {error}"))?;

    // EnergyPlus prints its progress, so the log goes to a file rather than a pipe that could fill.
    let log_path = workspace.join("energyplus.log");
    let log = fs::File::create(&log_path)
        .map_err(|error| format!("cannot create EnergyPlus's log: {error}"))?;
    let errors = log
        .try_clone()
        .map_err(|error| format!("cannot duplicate the log handle: {error}"))?;
    let mut command = Command::new(&executable);
    command
        .arg("-d")
        .arg("out")
        .arg("case.epJSON")
        .current_dir(&workspace)
        .stdout(log)
        .stderr(errors);

    let _ = output_with_timeout(command, timeout)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let summary =
        fs::read_to_string(workspace.join("out").join("eplusout.end")).unwrap_or_default();
    if !summary.contains("Completed Successfully") {
        let detail = fs::read_to_string(workspace.join("out").join("eplusout.err"))
            .unwrap_or_default()
            .lines()
            .find(|line| line.contains("** Severe  **") || line.contains("**  Fatal  **"))
            .unwrap_or("EnergyPlus did not report success")
            .trim()
            .to_string();
        let _ = fs::remove_dir_all(&workspace);
        return Err(format!(
            "EnergyPlus did not finish the design day: {detail}"
        ));
    }

    let csv = fs::read_to_string(workspace.join("out").join("eplusout.csv"))
        .map_err(|error| format!("EnergyPlus wrote no results file: {error}"))?;
    let (simulated_cooling_rate_w, simulated_zone_temperature_c) = parse_last_hour(&csv)?;
    let exact_cooling_rate_w = exact_cooling_rate();
    let error_percent =
        (simulated_cooling_rate_w - exact_cooling_rate_w).abs() / exact_cooling_rate_w * 100.0;

    let provenance_hash = provenance(&[
        case.as_bytes(),
        format!("{simulated_cooling_rate_w:.6}").as_bytes(),
        format!("{simulated_zone_temperature_c:.6}").as_bytes(),
    ]);

    let benchmark = EnergyPlusBenchmark {
        solver_version: version,
        executable: executable.display().to_string(),
        zone_volume_m3: ZONE_X_M * ZONE_Y_M * ZONE_Z_M,
        envelope_area_m2: envelope_area(),
        wall_u_value: wall_u_value(),
        inside_film_coefficient: INSIDE_FILM,
        outside_film_coefficient: OUTSIDE_FILM,
        wall_resistance: WALL_RESISTANCE,
        outside_temperature_c: OUTSIDE_TEMPERATURE_C,
        setpoint_c: SETPOINT_C,
        internal_gain_w: INTERNAL_GAIN_W,
        exact_cooling_rate_w,
        simulated_cooling_rate_w,
        simulated_zone_temperature_c,
        error_percent,
        accuracy_score: (1.0 - error_percent / 100.0).clamp(0.0, 1.0),
        elapsed_ms: elapsed_ms.max(1),
        provenance_hash,
    };
    let _ = fs::remove_dir_all(&workspace);
    Ok(benchmark)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The closed-form load is the benchmark's reference, so it is checked by hand here: the box
    /// has 110 m² of wall and `U = 1 / (1/3 + 1 + 1/25) = 0.72987 W/(m²·K)`.
    #[test]
    fn closed_form_cooling_load_matches_hand_calculation() {
        assert!((envelope_area() - 110.0).abs() < 1e-9);
        let u = 1.0 / (1.0 / 3.0 + 1.0 + 1.0 / 25.0);
        assert!((wall_u_value() - u).abs() < 1e-12);
        let expected = 500.0 + 110.0 * u * (35.0 - 24.0);
        assert!((exact_cooling_rate() - expected).abs() < 1e-9);
        assert!((expected - 1381.068).abs() < 0.01);
    }

    /// The case must be schema-valid JSON with every face present and no placeholder text left.
    #[test]
    fn case_text_is_complete_json() -> Result<(), String> {
        let text = case_text();
        assert!(
            !text.contains("placeholder"),
            "a template placeholder survived"
        );
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| format!("the case is not JSON: {error}"))?;
        let surfaces = value["BuildingSurface:Detailed"]
            .as_object()
            .ok_or("the case has no surfaces")?;
        assert_eq!(surfaces.len(), 6, "the box needs six faces");
        for face in [
            "Floor",
            "Roof",
            "South Wall",
            "North Wall",
            "East Wall",
            "West Wall",
        ] {
            assert_eq!(
                surfaces[face]["vertices"].as_array().map(Vec::len),
                Some(4),
                "{face} needs four vertices"
            );
        }
        let convection = value["SurfaceProperty:ConvectionCoefficients"]
            .as_object()
            .ok_or("the case has no convection coefficients")?;
        assert_eq!(convection.len(), 6);
        Ok(())
    }

    /// The results parser must find its columns by name and read the last row.
    #[test]
    fn parse_last_hour_reads_named_columns() -> Result<(), String> {
        let csv = "Date/Time,Environment:Site Outdoor Air Drybulb Temperature [C](Hourly),\
BOX:Zone Mean Air Temperature [C](Hourly),\
IDEAL LOADS:Zone Ideal Loads Zone Total Cooling Rate [W](Hourly)\n\
 07/21  01:00:00,35.0,24.0,900.0\n 07/21  02:00:00,35.0,24.0,1381.0679611650448\n";
        let (cooling, temperature) = parse_last_hour(csv)?;
        assert!((cooling - 1_381.067_961_165_044_8).abs() < 1e-9);
        assert!((temperature - 24.0).abs() < 1e-12);
        Ok(())
    }
}
