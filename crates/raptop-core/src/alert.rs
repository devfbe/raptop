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

/// 📏 A configurable threshold rule for a specific metric.
///
/// # Examples
///
/// ```
/// use raptop_core::alert::AlertRule;
///
/// let rule = AlertRule::new("CPU Usage", 50.0, 75.0, 90.0);
/// assert_eq!(rule.name, "CPU Usage");
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRule {
    /// Human-readable name for this rule (e.g., "CPU Usage", "Memory").
    pub name: String,
    /// Threshold for the "careful" level.
    pub careful_threshold: f32,
    /// Threshold for the "warning" level.
    pub warning_threshold: f32,
    /// Threshold for the "critical" level.
    pub critical_threshold: f32,
}

impl AlertRule {
    /// Create a new alert rule with the given thresholds.
    pub fn new(name: &str, careful: f32, warning: f32, critical: f32) -> Self {
        Self {
            name: name.to_string(),
            careful_threshold: careful,
            warning_threshold: warning,
            critical_threshold: critical,
        }
    }

    /// Evaluate a metric value against this rule's thresholds.
    pub fn evaluate(&self, value: f32) -> AlertLevel {
        if value >= self.critical_threshold {
            AlertLevel::Critical
        } else if value >= self.warning_threshold {
            AlertLevel::Warning
        } else if value >= self.careful_threshold {
            AlertLevel::Careful
        } else {
            AlertLevel::Ok
        }
    }
}

/// 📊 Current state of an active alert.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertState {
    /// The rule that triggered this alert.
    pub rule_name: String,
    /// Current severity level.
    pub level: AlertLevel,
    /// The metric value that triggered this level.
    pub current_value: f32,
    /// When this alert state began (UTC).
    pub since: chrono::DateTime<chrono::Utc>,
}

/// 🚨 The main alert engine that evaluates system snapshots.
///
/// Maintains a set of rules and tracks their current alert states.
///
/// # Examples
///
/// ```
/// use raptop_core::alert::{AlertEngine, AlertRule};
/// use raptop_core::models::SystemSnapshot;
///
/// let mut engine = AlertEngine::with_defaults();
/// let snapshot = SystemSnapshot::default();
/// let alerts = engine.evaluate(&snapshot);
/// assert!(!alerts.is_empty());
/// ```
#[derive(Debug, Clone)]
pub struct AlertEngine {
    /// The configured alert rules.
    rules: Vec<AlertRule>,
    /// Current alert states (one per rule).
    states: Vec<AlertState>,
}

impl AlertEngine {
    /// Create an alert engine with no rules.
    pub fn new() -> Self {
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
        let rules = vec![
            AlertRule::new("CPU Usage", 50.0, 75.0, 90.0),
            AlertRule::new("Memory Usage", 60.0, 80.0, 95.0),
            AlertRule::new("Swap Usage", 25.0, 50.0, 80.0),
        ];
        let states = rules
            .iter()
            .map(|rule| AlertState {
                rule_name: rule.name.clone(),
                level: AlertLevel::Ok,
                current_value: 0.0,
                since: chrono::Utc::now(),
            })
            .collect();
        Self { rules, states }
    }

    /// Add a custom alert rule.
    pub fn add_rule(&mut self, rule: AlertRule) {
        let state = AlertState {
            rule_name: rule.name.clone(),
            level: AlertLevel::Ok,
            current_value: 0.0,
            since: chrono::Utc::now(),
        };
        self.rules.push(rule);
        self.states.push(state);
    }

    /// Evaluate a system snapshot and return updated alert states.
    ///
    /// Updates internal state and returns a reference to all current alerts.
    pub fn evaluate(&mut self, snapshot: &SystemSnapshot) -> &[AlertState] {
        for (i, rule) in self.rules.iter().enumerate() {
            let value = match rule.name.as_str() {
                "CPU Usage" => snapshot.cpu.global_usage_percent,
                "Memory Usage" => snapshot.memory.used_percent(),
                "Swap Usage" => snapshot.memory.swap_used_percent(),
                _ => 0.0, // custom rules need explicit metric extraction
            };

            let new_level = rule.evaluate(value);
            let state = &mut self.states[i];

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

    #[test]
    fn test_alert_rule_evaluate() {
        let rule = AlertRule::new("test", 50.0, 75.0, 90.0);
        assert_eq!(rule.evaluate(10.0), AlertLevel::Ok);
        assert_eq!(rule.evaluate(55.0), AlertLevel::Careful);
        assert_eq!(rule.evaluate(80.0), AlertLevel::Warning);
        assert_eq!(rule.evaluate(95.0), AlertLevel::Critical);
    }

    #[test]
    fn test_alert_rule_evaluate_boundary_values() {
        let rule = AlertRule::new("test", 50.0, 75.0, 90.0);
        assert_eq!(rule.evaluate(49.9), AlertLevel::Ok);
        assert_eq!(rule.evaluate(50.0), AlertLevel::Careful);
        assert_eq!(rule.evaluate(75.0), AlertLevel::Warning);
        assert_eq!(rule.evaluate(90.0), AlertLevel::Critical);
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
        let mut engine = AlertEngine::new();
        engine.add_rule(AlertRule::new("Custom", 10.0, 20.0, 30.0));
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
