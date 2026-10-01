//! # 🚨 Alert Engine
//!
//! A threshold-based alert system inspired by glances' 4-tier alert levels.
//!
//! The alert engine evaluates system metrics against configurable thresholds
//! and produces alerts with severity levels. This is **frontend-agnostic** —
//! any frontend can use these alerts to color-code widgets, show notifications,
//! or trigger actions.
//!
//! ## 🎚️ Alert Levels
//!
//! | Level    | Meaning                              | Typical Color |
//! |----------|--------------------------------------|---------------|
//! | Ok       | Normal operation                     | Green         |
//! | Careful  | Worth monitoring, approaching limits | Blue          |
//! | Warning  | Needs attention                      | Yellow/Magenta|
//! | Critical | Immediate action required            | Red           |

use serde::{Deserialize, Serialize};

use crate::models::SystemSnapshot;

/// 🎚️ Severity level for an alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AlertLevel {
    /// ✅ Everything is fine.
    Ok,
    /// 💙 Worth monitoring — approaching a threshold.
    Careful,
    /// ⚠️ Needs attention — threshold exceeded.
    Warning,
    /// 🔴 Critical — immediate action required.
    Critical,
}

impl std::fmt::Display for AlertLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ok => write!(f, "OK"),
            Self::Careful => write!(f, "CAREFUL"),
            Self::Warning => write!(f, "WARNING"),
            Self::Critical => write!(f, "CRITICAL"),
        }
    }
}

/// 📐 The value of a snapshot an [`AlertRule`] watches.
///
/// # Examples
///
/// ```
/// use raptop_core::alert::Metric;
/// use raptop_core::models::SystemSnapshot;
///
/// let mut snapshot = SystemSnapshot::default();
/// snapshot.cpu.global_usage_percent = 42.0;
/// assert_eq!(Metric::CpuUsage.value(&snapshot), 42.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Metric {
    /// Overall CPU usage in percent.
    CpuUsage,
    /// RAM in use, in percent of the total.
    MemoryUsage,
    /// Swap in use, in percent of the total.
    SwapUsage,
    /// The fullest mounted file system, in percent used.
    DiskUsage,
    /// The hottest temperature sensor, in °C.
    Temperature,
    /// The 1-minute load average per logical CPU, in percent.
    LoadPerCpu,
}

impl Metric {
    /// The current value of this metric in `snapshot`. `NaN` when the
    /// snapshot holds nothing to measure (no disks, no sensors, no CPUs).
    pub fn value(self, snapshot: &SystemSnapshot) -> f32 {
        match self {
            Self::CpuUsage => snapshot.cpu.global_usage_percent,
            Self::MemoryUsage => snapshot.memory.used_percent(),
            Self::SwapUsage => snapshot.memory.swap_used_percent(),
            Self::DiskUsage => max_or_nan(snapshot.disks.iter().map(|d| d.used_percent())),
            Self::Temperature => max_or_nan(snapshot.sensors.iter().map(|s| s.temperature_celsius)),
            Self::LoadPerCpu => match snapshot.cpu.cores.len() {
                0 => f32::NAN,
                cpus => (snapshot.load_average.one / cpus as f64 * 100.0) as f32,
            },
        }
    }
}

/// The largest of `values`, ignoring NaNs; `NaN` if there is none.
fn max_or_nan(values: impl Iterator<Item = f32>) -> f32 {
    values.filter(|v| !v.is_nan()).fold(f32::NAN, f32::max)
}

/// ❌ Why an [`AlertRule`] could not be created.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum AlertRuleError {
    /// A threshold is NaN or infinite.
    #[error("alert rule {name:?}: thresholds must be finite numbers")]
    NotFinite {
        /// The rule's name.
        name: String,
    },
    /// The thresholds are not in rising order.
    #[error(
        "alert rule {name:?}: thresholds must rise from careful to warning to critical \
         (got {careful}, {warning}, {critical})"
    )]
    NotAscending {
        /// The rule's name.
        name: String,
        /// The careful threshold given.
        careful: f32,
        /// The warning threshold given.
        warning: f32,
        /// The critical threshold given.
        critical: f32,
    },
}

/// 📏 A threshold rule for one [`Metric`].
///
/// Thresholds are checked on creation: finite, and
/// `careful <= warning <= critical`.
///
/// # Examples
///
/// ```
/// use raptop_core::alert::{AlertLevel, AlertRule, Metric};
///
/// let rule = AlertRule::new("CPU Usage", Metric::CpuUsage, 50.0, 75.0, 90.0)?;
/// assert_eq!(rule.name(), "CPU Usage");
/// assert_eq!(rule.evaluate(80.0), Some(AlertLevel::Warning));
/// assert_eq!(rule.evaluate(f32::NAN), None);
/// assert!(AlertRule::new("bad", Metric::CpuUsage, 90.0, 75.0, 50.0).is_err());
/// # Ok::<(), raptop_core::alert::AlertRuleError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "AlertRuleSpec")]
pub struct AlertRule {
    name: String,
    metric: Metric,
    careful_threshold: f32,
    warning_threshold: f32,
    critical_threshold: f32,
}

/// An [`AlertRule`] as stored, before its thresholds are checked.
#[derive(Deserialize)]
struct AlertRuleSpec {
    name: String,
    metric: Metric,
    careful_threshold: f32,
    warning_threshold: f32,
    critical_threshold: f32,
}

impl TryFrom<AlertRuleSpec> for AlertRule {
    type Error = AlertRuleError;

    fn try_from(spec: AlertRuleSpec) -> Result<Self, Self::Error> {
        Self::new(
            &spec.name,
            spec.metric,
            spec.careful_threshold,
            spec.warning_threshold,
            spec.critical_threshold,
        )
    }
}

impl AlertRule {
    /// A rule named `name` that watches `metric` with the given thresholds.
    ///
    /// # Errors
    ///
    /// When a threshold is not finite or they do not rise from `careful`
    /// to `warning` to `critical`.
    pub fn new(
        name: &str,
        metric: Metric,
        careful: f32,
        warning: f32,
        critical: f32,
    ) -> Result<Self, AlertRuleError> {
        if ![careful, warning, critical].iter().all(|t| t.is_finite()) {
            return Err(AlertRuleError::NotFinite {
                name: name.to_string(),
            });
        }
        if careful > warning || warning > critical {
            return Err(AlertRuleError::NotAscending {
                name: name.to_string(),
                careful,
                warning,
                critical,
            });
        }
        Ok(Self {
            name: name.to_string(),
            metric,
            careful_threshold: careful,
            warning_threshold: warning,
            critical_threshold: critical,
        })
    }

    /// The rule's human-readable name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The metric the rule watches.
    pub fn metric(&self) -> Metric {
        self.metric
    }

    /// The `(careful, warning, critical)` thresholds.
    pub fn thresholds(&self) -> (f32, f32, f32) {
        (
            self.careful_threshold,
            self.warning_threshold,
            self.critical_threshold,
        )
    }

    /// The level `value` reaches, or `None` for `NaN` — no reading is no
    /// reason to raise or to clear an alert.
    pub fn evaluate(&self, value: f32) -> Option<AlertLevel> {
        if value.is_nan() {
            return None;
        }
        Some(AlertEngine::evaluate_value(
            value,
            self.careful_threshold,
            self.warning_threshold,
            self.critical_threshold,
        ))
    }
}

/// 📊 Current state of an active alert.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertState {
    /// The rule that triggered this alert.
    pub rule_name: String,
    /// Current severity level.
    pub level: AlertLevel,
    /// The metric value that triggered this level (`NaN` if there has
    /// been no reading yet).
    pub current_value: f32,
    /// When this alert state began (UTC).
    pub since: chrono::DateTime<chrono::Utc>,
}

impl AlertState {
    fn new(rule: &AlertRule) -> Self {
        Self {
            rule_name: rule.name.clone(),
            level: AlertLevel::Ok,
            current_value: f32::NAN,
            since: chrono::Utc::now(),
        }
    }
}

/// 🚨 The main alert engine that evaluates system snapshots.
///
/// Maintains a set of rules and tracks their current alert states.
///
/// # Examples
///
/// ```
/// use raptop_core::alert::{AlertEngine, AlertLevel};
/// use raptop_core::models::SystemSnapshot;
///
/// let mut engine = AlertEngine::new();
/// let mut snapshot = SystemSnapshot::default();
/// snapshot.cpu.global_usage_percent = 95.0;
/// engine.evaluate(&snapshot);
/// assert_eq!(engine.worst_level(), AlertLevel::Critical);
/// ```
#[derive(Debug, Clone)]
pub struct AlertEngine {
    /// The configured alert rules.
    rules: Vec<AlertRule>,
    /// Current alert states (one per rule).
    states: Vec<AlertState>,
}

impl AlertEngine {
    /// An alert engine with the default rules — the same as
    /// [`AlertEngine::default`] and [`AlertEngine::with_defaults`].
    pub fn new() -> Self {
        Self::with_defaults()
    }

    /// An alert engine without any rules; add them with
    /// [`AlertEngine::add_rule`].
    pub fn without_rules() -> Self {
        Self {
            rules: Vec::new(),
            states: Vec::new(),
        }
    }

    /// Create an alert engine with sensible default thresholds.
    ///
    /// Default rules:
    /// - CPU: careful=50%, warning=75%, critical=90%
    /// - Memory: careful=60%, warning=80%, critical=95%
    /// - Swap: careful=25%, warning=50%, critical=80%
    pub fn with_defaults() -> Self {
        let mut engine = Self::without_rules();
        let defaults = [
            ("CPU Usage", Metric::CpuUsage, 50.0, 75.0, 90.0),
            ("Memory Usage", Metric::MemoryUsage, 60.0, 80.0, 95.0),
            ("Swap Usage", Metric::SwapUsage, 25.0, 50.0, 80.0),
        ];
        for (name, metric, careful, warning, critical) in defaults {
            let rule = AlertRule::new(name, metric, careful, warning, critical)
                .expect("default thresholds are finite and ascending");
            engine.add_rule(rule);
        }
        engine
    }

    /// Add an alert rule.
    pub fn add_rule(&mut self, rule: AlertRule) {
        self.states.push(AlertState::new(&rule));
        self.rules.push(rule);
    }

    /// The configured rules.
    pub fn rules(&self) -> &[AlertRule] {
        &self.rules
    }

    /// Evaluate a system snapshot and return updated alert states.
    ///
    /// Updates internal state and returns a reference to all current alerts.
    /// A rule whose metric has no reading (`NaN`) keeps its previous state.
    pub fn evaluate(&mut self, snapshot: &SystemSnapshot) -> &[AlertState] {
        for (rule, state) in self.rules.iter().zip(&mut self.states) {
            let value = rule.metric.value(snapshot);
            let Some(new_level) = rule.evaluate(value) else {
                continue;
            };

            // Reset timestamp if level changed
            if state.level != new_level {
                state.since = chrono::Utc::now();
            }
            state.level = new_level;
            state.current_value = value;
        }
        &self.states
    }

    /// Get the current alert states without re-evaluating.
    pub fn current_states(&self) -> &[AlertState] {
        &self.states
    }

    /// Get the highest (worst) alert level across all rules.
    pub fn worst_level(&self) -> AlertLevel {
        self.states
            .iter()
            .map(|s| s.level)
            .max()
            .unwrap_or(AlertLevel::Ok)
    }

    /// Evaluate a single metric value for the given alert level.
    /// Useful for frontends that want to color individual widgets.
    pub fn evaluate_value(value: f32, careful: f32, warning: f32, critical: f32) -> AlertLevel {
        if value >= critical {
            AlertLevel::Critical
        } else if value >= warning {
            AlertLevel::Warning
        } else if value >= careful {
            AlertLevel::Careful
        } else {
            AlertLevel::Ok
        }
    }
}

impl Default for AlertEngine {
    fn default() -> Self {
        Self::with_defaults()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_alert_level_ordering() {
        assert!(AlertLevel::Critical > AlertLevel::Warning);
        assert!(AlertLevel::Warning > AlertLevel::Careful);
        assert!(AlertLevel::Careful > AlertLevel::Ok);
    }

    #[test]
    fn test_alert_level_display() {
        assert_eq!(AlertLevel::Ok.to_string(), "OK");
        assert_eq!(AlertLevel::Critical.to_string(), "CRITICAL");
    }

    fn rule(name: &str, metric: Metric, careful: f32, warning: f32, critical: f32) -> AlertRule {
        AlertRule::new(name, metric, careful, warning, critical).expect("valid rule")
    }

    #[test]
    fn test_alert_rule_evaluate() {
        let rule = rule("test", Metric::CpuUsage, 50.0, 75.0, 90.0);
        assert_eq!(rule.evaluate(10.0), Some(AlertLevel::Ok));
        assert_eq!(rule.evaluate(55.0), Some(AlertLevel::Careful));
        assert_eq!(rule.evaluate(80.0), Some(AlertLevel::Warning));
        assert_eq!(rule.evaluate(95.0), Some(AlertLevel::Critical));
    }

    #[test]
    fn test_alert_rule_evaluate_boundary_values() {
        let rule = rule("test", Metric::CpuUsage, 50.0, 75.0, 90.0);
        assert_eq!(rule.evaluate(49.9), Some(AlertLevel::Ok));
        assert_eq!(rule.evaluate(50.0), Some(AlertLevel::Careful));
        assert_eq!(rule.evaluate(75.0), Some(AlertLevel::Warning));
        assert_eq!(rule.evaluate(90.0), Some(AlertLevel::Critical));
    }

    #[test]
    fn test_alert_rule_nan_is_no_reading_not_ok() {
        let rule = rule("test", Metric::CpuUsage, 50.0, 75.0, 90.0);
        assert_eq!(rule.evaluate(f32::NAN), None);
    }

    #[test]
    fn test_alert_rule_rejects_bad_thresholds() {
        assert!(matches!(
            AlertRule::new("x", Metric::CpuUsage, 90.0, 75.0, 50.0),
            Err(AlertRuleError::NotAscending { .. })
        ));
        assert!(matches!(
            AlertRule::new("x", Metric::CpuUsage, f32::NAN, 75.0, 90.0),
            Err(AlertRuleError::NotFinite { .. })
        ));
        assert!(AlertRule::new("x", Metric::CpuUsage, 50.0, 50.0, 50.0).is_ok());
    }

    #[test]
    fn test_alert_rule_deserialization_checks_thresholds() {
        let bad = r#"{"name":"x","metric":"CpuUsage","careful_threshold":9.0,"warning_threshold":5.0,"critical_threshold":1.0}"#;
        assert!(serde_json::from_str::<AlertRule>(bad).is_err());
        let good =
            serde_json::to_string(&rule("x", Metric::DiskUsage, 1.0, 5.0, 9.0)).expect("serialize");
        let back: AlertRule = serde_json::from_str(&good).expect("deserialize");
        assert_eq!(back.metric(), Metric::DiskUsage);
    }

    #[test]
    fn test_custom_rule_watches_its_metric_whatever_its_name() {
        // A custom rule used to evaluate 0 forever: only the three default
        // names were bound to a metric.
        let mut engine = AlertEngine::without_rules();
        engine.add_rule(rule("RAM", Metric::MemoryUsage, 10.0, 20.0, 30.0));
        engine.add_rule(rule("Disks", Metric::DiskUsage, 50.0, 80.0, 90.0));
        let mut snapshot = SystemSnapshot::default();
        snapshot.memory.total_bytes = 100;
        snapshot.memory.used_bytes = 25;
        snapshot.disks.push(crate::models::DiskSnapshot {
            total_bytes: 100,
            available_bytes: 15,
            ..Default::default()
        });
        let states = engine.evaluate(&snapshot);
        assert_eq!(states[0].level, AlertLevel::Warning);
        assert_eq!(states[1].level, AlertLevel::Warning);
    }

    #[test]
    fn test_rule_without_a_reading_keeps_its_state() {
        let mut engine = AlertEngine::without_rules();
        engine.add_rule(rule("Hot", Metric::Temperature, 60.0, 80.0, 90.0));
        let mut snapshot = SystemSnapshot::default();
        snapshot.sensors.push(crate::models::SensorSnapshot {
            temperature_celsius: 85.0,
            ..Default::default()
        });
        engine.evaluate(&snapshot);
        assert_eq!(engine.worst_level(), AlertLevel::Warning);
        // The sensor disappeared: no reading is not "all clear".
        snapshot.sensors.clear();
        engine.evaluate(&snapshot);
        assert_eq!(engine.worst_level(), AlertLevel::Warning);
    }

    #[test]
    fn test_new_and_default_agree() {
        assert_eq!(AlertEngine::new().rules(), AlertEngine::default().rules());
        assert!(AlertEngine::without_rules().rules().is_empty());
    }

    #[test]
    fn test_alert_engine_defaults() {
        let engine = AlertEngine::with_defaults();
        assert_eq!(engine.rules.len(), 3);
        assert_eq!(engine.states.len(), 3);
    }

    #[test]
    fn test_alert_engine_evaluate_snapshot() {
        let mut engine = AlertEngine::with_defaults();
        let snapshot = SystemSnapshot::default();
        let alerts = engine.evaluate(&snapshot);
        // All values are 0, so everything should be Ok
        assert!(alerts.iter().all(|a| a.level == AlertLevel::Ok));
    }

    #[test]
    fn test_alert_engine_high_cpu() {
        let mut engine = AlertEngine::with_defaults();
        let mut snapshot = SystemSnapshot::default();
        snapshot.cpu.global_usage_percent = 95.0;
        engine.evaluate(&snapshot);
        assert_eq!(engine.worst_level(), AlertLevel::Critical);
    }

    #[test]
    fn test_alert_engine_add_custom_rule() {
        let mut engine = AlertEngine::without_rules();
        engine.add_rule(rule("Custom", Metric::LoadPerCpu, 10.0, 20.0, 30.0));
        assert_eq!(engine.rules.len(), 1);
    }

    #[test]
    fn test_evaluate_value_static() {
        assert_eq!(
            AlertEngine::evaluate_value(5.0, 10.0, 20.0, 30.0),
            AlertLevel::Ok
        );
        assert_eq!(
            AlertEngine::evaluate_value(15.0, 10.0, 20.0, 30.0),
            AlertLevel::Careful
        );
        assert_eq!(
            AlertEngine::evaluate_value(25.0, 10.0, 20.0, 30.0),
            AlertLevel::Warning
        );
        assert_eq!(
            AlertEngine::evaluate_value(35.0, 10.0, 20.0, 30.0),
            AlertLevel::Critical
        );
    }
}
