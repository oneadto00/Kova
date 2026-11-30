pub mod diagnostics;
pub mod event_bus;
pub mod log_ring;
pub mod remediation;

use std::sync::Arc;

use crate::security::SecurityEngine;
use crate::telemetry::diagnostics::DiagnosticBus;
use crate::telemetry::event_bus::EventBus;
use crate::telemetry::log_ring::LogRing;
use crate::telemetry::remediation::RemediationEngine;

/// P4 · Telemetry, Diagnostics & Remediation Bus composite primitive.
pub struct TelemetryEngine {
    pub event_bus: Arc<EventBus>,
    pub log_ring: Arc<LogRing>,
    pub diagnostics: Arc<DiagnosticBus>,
    pub remediation: Arc<RemediationEngine>,
}

impl TelemetryEngine {
    pub fn new(security: Arc<SecurityEngine>) -> Self {
        let event_bus = Arc::new(EventBus::new());
        let log_ring = Arc::new(LogRing::new(
            security.redactor.clone(),
            Arc::clone(&event_bus),
        ));
        let diagnostics = Arc::new(DiagnosticBus::new(
            security.redactor.clone(),
            Arc::clone(&event_bus),
        ));
        let remediation = Arc::new(RemediationEngine::new(
            security,
            Arc::clone(&diagnostics),
            Arc::clone(&event_bus),
        ));
        Self {
            event_bus,
            log_ring,
            diagnostics,
            remediation,
        }
    }
}
