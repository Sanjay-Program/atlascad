//! Real KiCad benchmark adapter, running `kicad-cli pcb drc`.
//!
//! KiCad's design rule check compares copper geometry against the board's clearance rule. This
//! adapter builds two boards whose answer is fixed before the check runs: three pairs of tracks on
//! separate nets with edge-to-edge gaps of 0.10 mm, 0.15 mm and 0.05 mm under the default 0.20 mm
//! clearance, so exactly three clearance violations must be reported, and a second board with gaps
//! of 0.75 mm, 2.00 mm and 0.30 mm, where none can be.
//!
//! Both counts follow from the geometry and the rule alone; nothing is read back from the report to
//! decide what the answer should be. The check also exercises the board parser, the rule engine and
//! the JSON report.
//!
//! Discovery: `ATLAS_KICAD` names `kicad-cli` or its directory, `kicad-cli` on `PATH`, or the
//! `org.kicad.KiCad` Flatpak, which is run through `flatpak run --command=kicad-cli`.

use crate::process::{output_with_timeout, provenance};
use serde::Serialize;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// Default netclass clearance of a board with no rule overrides, in millimetres.
const CLEARANCE_RULE_MM: f64 = 0.20;
/// Track width, in millimetres. The gap between two tracks is measured edge to edge.
const TRACK_WIDTH_MM: f64 = 0.25;
/// Gaps below the rule: each pair must produce one clearance violation.
const VIOLATING_GAPS_MM: [f64; 3] = [0.10, 0.15, 0.05];
/// Gaps above the rule: no pair may produce one.
const COMPLIANT_GAPS_MM: [f64; 3] = [0.75, 2.00, 0.30];
/// Vertical distance between pairs, in millimetres, so no pair interacts with another.
const PAIR_PITCH_MM: f64 = 4.0;
const TRACK_START_X_MM: f64 = 10.0;
const TRACK_END_X_MM: f64 = 50.0;
const FIRST_TRACK_Y_MM: f64 = 10.0;

/// Verified result of one real KiCad run.
#[derive(Debug, Clone, Serialize)]
pub struct KicadBenchmark {
    /// KiCad release, read from `kicad-cli --version`.
    pub solver_version: String,
    /// The interpreter that was run (`kicad-cli`, or `flatpak` for the Flatpak build).
    pub executable: String,
    /// Clearance rule the check applied, in millimetres.
    pub clearance_rule_mm: f64,
    pub track_width_mm: f64,
    /// Gaps built below the rule.
    pub violating_gaps_mm: Vec<f64>,
    /// Gaps built above the rule.
    pub compliant_gaps_mm: Vec<f64>,
    /// Violations the violating board must report: one per gap below the rule.
    pub expected_violating: usize,
    pub reported_violating: usize,
    /// Violations the compliant board must report: none.
    pub expected_compliant: usize,
    pub reported_compliant: usize,
    /// `|reported − expected|` over both boards, as a percentage of the expected total.
    pub error_percent: f64,
    /// `1 - error_percent / 100`, clamped to `[0, 1]`; not a certification.
    pub accuracy_score: f64,
    pub elapsed_ms: u64,
    /// FNV-1a over both board files and the reported counts.
    pub provenance_hash: String,
}

/// How to start `kicad-cli`: a direct binary, or the Flatpak app run through `flatpak`.
struct Invocation {
    program: PathBuf,
    /// Arguments that come before the `pcb drc` subcommand.
    prefix: Vec<String>,
    /// What to print as the executable.
    description: String,
}

/// The `kicad-cli` executable, when one is installed directly.
fn direct_binary() -> Option<PathBuf> {
    if let Ok(configured) = env::var("ATLAS_KICAD") {
        let path = PathBuf::from(&configured);
        if path.is_file() {
            return Some(path);
        }
        let binary = path.join("kicad-cli");
        if binary.is_file() {
            return Some(binary);
        }
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|directory| directory.join("kicad-cli"))
        .find(|candidate| candidate.is_file())
}

/// The `flatpak` executable, when the KiCad Flatpak is installed for this user.
fn flatpak_kicad() -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let flatpak = env::split_paths(&path)
        .map(|directory| directory.join("flatpak"))
        .find(|candidate| candidate.is_file())?;
    let mut command = Command::new(&flatpak);
    command
        .arg("info")
        .arg("org.kicad.KiCad")
        .env("FLATPAK_QUIET", "1");
    let outcome = output_with_timeout(command, Duration::from_secs(30)).ok()?;
    outcome.status.success().then_some(flatpak)
}

/// The command line that starts `kicad-cli`.
fn invocation() -> Option<Invocation> {
    if let Some(binary) = direct_binary() {
        return Some(Invocation {
            description: binary.display().to_string(),
            program: binary,
            prefix: Vec::new(),
        });
    }
    let flatpak = flatpak_kicad()?;
    Some(Invocation {
        description: format!(
            "{} run --command=kicad-cli org.kicad.KiCad",
            flatpak.display()
        ),
        program: flatpak,
        prefix: vec![
            "run".to_string(),
            "--command=kicad-cli".to_string(),
            "org.kicad.KiCad".to_string(),
        ],
    })
}

/// The `kicad-cli` command, when a usable installation is present.
#[must_use]
pub fn discover_executable() -> Option<PathBuf> {
    invocation().map(|invocation| invocation.program)
}

/// The interpreter and its release, when KiCad answers.
#[must_use]
pub fn available() -> Option<(PathBuf, String)> {
    let invocation = invocation()?;
    let version = probe(&invocation).ok()?;
    Some((invocation.program, version))
}

/// Detected KiCad release, or an error naming the missing installation.
pub fn probe_version() -> Result<String, String> {
    let invocation = invocation()
        .ok_or("KiCad is not installed: put kicad-cli on PATH, set ATLAS_KICAD, or install the org.kicad.KiCad Flatpak")?;
    probe(&invocation)
}

/// The release from `kicad-cli --version`, for example `10.0.8`.
fn probe(invocation: &Invocation) -> Result<String, String> {
    let mut command = Command::new(&invocation.program);
    command.args(&invocation.prefix).arg("--version");
    let outcome = output_with_timeout(command, Duration::from_secs(60))?;
    if !outcome.status.success() {
        return Err(format!(
            "kicad-cli --version failed: {}",
            String::from_utf8_lossy(&outcome.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&outcome.stdout);
    let version = text
        .split_whitespace()
        .find(|token| {
            token.starts_with(|character: char| character.is_ascii_digit()) && token.contains('.')
        })
        .map(str::to_string)
        .ok_or_else(|| format!("cannot read the KiCad release from: {}", text.trim()))?;
    Ok(version)
}

/// One board, as the three gap pairs it contains.
struct Board {
    name: &'static str,
    gaps_mm: Vec<f64>,
}

impl Board {
    /// Board text: two nets, one track pair per gap, and an outline.
    fn text(&self) -> String {
        let mut text = String::from(
            "(kicad_pcb\n\
             \t(version 20241229)\n\
             \t(generator \"atlas-benchmark\")\n\
             \t(generator_version \"10.0\")\n\
             \t(general (thickness 1.6) (legacy_teardrops no))\n\
             \t(paper \"A4\")\n\
             \t(layers\n\
             \t\t(0 \"F.Cu\" signal)\n\
             \t\t(31 \"B.Cu\" signal)\n\
             \t\t(36 \"B.SilkS\" user \"B.Silkscreen\")\n\
             \t\t(37 \"F.SilkS\" user \"F.Silkscreen\")\n\
             \t\t(38 \"B.Mask\" user)\n\
             \t\t(39 \"F.Mask\" user)\n\
             \t\t(44 \"Edge.Cuts\" user)\n\
             \t)\n\
             \t(setup (pad_to_mask_clearance 0))\n\
             \t(net 0 \"\")\n\
             \t(net 1 \"ATLAS_A\")\n\
             \t(net 2 \"ATLAS_B\")\n",
        );
        for (index, gap) in self.gaps_mm.iter().enumerate() {
            let y = FIRST_TRACK_Y_MM + PAIR_PITCH_MM * index as f64;
            let pair = y + TRACK_WIDTH_MM + gap;
            text.push_str(&format!(
                "\t(segment (start {TRACK_START_X_MM} {y}) (end {TRACK_END_X_MM} {y}) \
                 (width {TRACK_WIDTH_MM}) (layer \"F.Cu\") (net 1))\n\
                 \t(segment (start {TRACK_START_X_MM} {pair}) (end {TRACK_END_X_MM} {pair}) \
                 (width {TRACK_WIDTH_MM}) (layer \"F.Cu\") (net 2))\n"
            ));
        }
        text.push_str(
            "\t(gr_rect (start 5 5) (end 60 40) (stroke (width 0.1) (type default)) (fill none) \
             (layer \"Edge.Cuts\"))\n)\n",
        );
        text
    }

    /// Clearance violations this board must produce, from the rule and the gaps.
    fn expected_violations(&self) -> usize {
        self.gaps_mm
            .iter()
            .filter(|gap| **gap < CLEARANCE_RULE_MM)
            .count()
    }
}

/// The two boards the benchmark checks.
fn boards() -> [Board; 2] {
    [
        Board {
            name: "violating",
            gaps_mm: VIOLATING_GAPS_MM.to_vec(),
        },
        Board {
            name: "compliant",
            gaps_mm: COMPLIANT_GAPS_MM.to_vec(),
        },
    ]
}

/// Count the clearance violations in a `kicad-cli` JSON report.
///
/// Only `clearance` entries are counted: a board with floating track ends also reports
/// `unconnected_items`, which is a different finding and is not what this case constructs.
fn count_clearance_violations(report: &str) -> Result<usize, String> {
    let value: serde_json::Value = serde_json::from_str(report)
        .map_err(|error| format!("cannot parse the DRC report: {error}"))?;
    let violations = value
        .get("violations")
        .and_then(serde_json::Value::as_array)
        .ok_or("the DRC report has no violations array")?;
    Ok(violations
        .iter()
        .filter(|violation| {
            violation.get("type").and_then(serde_json::Value::as_str) == Some("clearance")
        })
        .count())
}

/// Run the DRC over both boards and compare the reported counts with the constructed ones.
pub fn run_drc_benchmark(timeout: Duration) -> Result<KicadBenchmark, String> {
    let invocation = invocation().ok_or(
        "KiCad is not installed: put kicad-cli on PATH, set ATLAS_KICAD, or install the org.kicad.KiCad Flatpak",
    )?;
    let version = probe(&invocation)?;
    let started = Instant::now();
    // The Flatpak build cannot see the host's /tmp, so the case lives under the user's cache
    // directory; a direct kicad-cli reads it there just as well.
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(env::temp_dir);
    let workspace = base.join(format!(
        "atlas-kicad-{}-{}",
        std::process::id(),
        started.elapsed().as_nanos()
    ));
    fs::create_dir_all(&workspace)
        .map_err(|error| format!("cannot create the case directory: {error}"))?;

    let mut board_texts = Vec::new();
    let mut results = Vec::new();
    for board in boards() {
        let text = board.text();
        let board_path = workspace.join(format!("{}.kicad_pcb", board.name));
        let report_path = workspace.join(format!("{}-drc.json", board.name));
        fs::write(&board_path, &text)
            .map_err(|error| format!("cannot write {}: {error}", board.name))?;
        let mut command = Command::new(&invocation.program);
        command
            .args(&invocation.prefix)
            .args([
                "pcb",
                "drc",
                "--format",
                "json",
                "--severity-error",
                "--output",
            ])
            .arg(&report_path)
            .arg(&board_path)
            .current_dir(&workspace);
        let outcome = output_with_timeout(command, timeout)?;
        let report = fs::read_to_string(&report_path).map_err(|error| {
            format!(
                "kicad-cli wrote no report for the {} board: {error}; stderr: {}",
                board.name,
                String::from_utf8_lossy(&outcome.stderr).trim()
            )
        })?;
        let reported = count_clearance_violations(&report)?;
        board_texts.push(text);
        results.push((board.name, board.expected_violations(), reported));
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let expected_violating = results[0].1;
    let reported_violating = results[0].2;
    let expected_compliant = results[1].1;
    let reported_compliant = results[1].2;
    let expected_total = expected_violating + expected_compliant;
    let reported_total = reported_violating + reported_compliant;
    let error_percent = if expected_total == 0 {
        0.0
    } else {
        (reported_total as f64 - expected_total as f64).abs() / expected_total as f64 * 100.0
    };

    let provenance_hash = provenance(&[
        board_texts[0].as_bytes(),
        board_texts[1].as_bytes(),
        format!("{reported_violating}/{reported_compliant}").as_bytes(),
    ]);

    let benchmark = KicadBenchmark {
        solver_version: version,
        executable: invocation.description,
        clearance_rule_mm: CLEARANCE_RULE_MM,
        track_width_mm: TRACK_WIDTH_MM,
        violating_gaps_mm: VIOLATING_GAPS_MM.to_vec(),
        compliant_gaps_mm: COMPLIANT_GAPS_MM.to_vec(),
        expected_violating,
        reported_violating,
        expected_compliant,
        reported_compliant,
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

    /// The expected counts follow from the rule and the gaps alone.
    #[test]
    fn expected_counts_follow_from_the_clearance_rule() {
        let [violating, compliant] = boards();
        assert_eq!(violating.expected_violations(), 3);
        assert_eq!(compliant.expected_violations(), 0);
        for gap in VIOLATING_GAPS_MM {
            assert!(gap < CLEARANCE_RULE_MM, "{gap} is not below the rule");
        }
        for gap in COMPLIANT_GAPS_MM {
            assert!(gap >= CLEARANCE_RULE_MM, "{gap} is not above the rule");
        }
    }

    /// Each pair must be drawn as two tracks whose edges are exactly `gap` apart.
    #[test]
    fn board_text_places_each_pair_at_its_gap() {
        let board = &boards()[0];
        let text = board.text();
        assert_eq!(text.matches("(segment").count(), 6);
        for (index, gap) in board.gaps_mm.iter().enumerate() {
            let y = FIRST_TRACK_Y_MM + PAIR_PITCH_MM * index as f64;
            let second = y + TRACK_WIDTH_MM + gap;
            assert!(
                text.contains(&format!("(start 10 {y})")),
                "missing track at {y}"
            );
            assert!(
                text.contains(&format!("(start 10 {second})")),
                "missing track at {second}"
            );
        }
    }

    /// The parser counts clearance entries and ignores the rest of the report.
    #[test]
    fn clearance_violations_are_counted_by_type() -> Result<(), String> {
        let report = r#"{"violations":[
            {"type":"clearance","severity":"error"},
            {"type":"clearance","severity":"error"},
            {"type":"silk_over_copper","severity":"error"}],
            "unconnected_items":[{"type":"unconnected_items"}]}"#;
        assert_eq!(count_clearance_violations(report)?, 2);
        assert!(count_clearance_violations("{\"violations\":5}").is_err());
        Ok(())
    }
}
